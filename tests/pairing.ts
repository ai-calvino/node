// Local integration with a sibling calvino-auth checkout. No real accounts or external traffic.
import assert from 'node:assert/strict'
import { mkdtempSync, realpathSync, rmSync, statSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { familyRequest, familyBinding } from '../../calvino-auth/family.ts'
import { familyBroker } from '../../calvino-auth/family-broker.ts'

const id = 'private_' + crypto.randomUUID()
const owner = 'b'.repeat(64)
const db = new Map<string, unknown>([['room:' + id, {
  label: 'Demo', owner, active: true, mode: 'family', people: [{user:owner}],
}]])
const store = {
  get: async (k:string) => structuredClone(db.get(k)),
  put: async (k:string,v:unknown) => db.set(k,structuredClone(v)),
  delete: async (k:string) => db.delete(k),
}
const env = {ACCOUNTS:{getByName: (name: string) => ({
  async membership(user,form) {
    try {return await familyBinding(store,user,form)}
    catch(e) {return {message:e.message,status:e.status || 500}}
  },
  async request(op, form) {
    try {return await familyBroker(store, op, form)}
    catch(e) {return {message:e.message,status:e.status || 500}}
  },
})}}
const home = mkdtempSync(join(tmpdir(),'calvino-node-'))
const workdir = realpathSync(home)
let unavailable = false
let requests = 0
const server = Bun.serve({
  hostname:'127.0.0.1',port:0,
  fetch(req) {
    if(new URL(req.url).pathname!=='/api/family/node') return new Response(null,{status:404})
    ++requests
    if(unavailable) return new Response(null,{status:503})
    return familyRequest(req,env,null)
  },
})
const url = server.url.origin
const exe = join(import.meta.dir,'../target/debug/calvino'+(process.platform==='win32'?'.exe':''))
const state = join(home,process.platform==='win32'?'Calvino/Node/identity.dpapi':process.platform==='darwin'?'Library/Application Support/Calvino/Node/identity.json':'.local/state/calvino-node/identity.json')
async function cli(args:string[],input='',timeout=12000){
  const proc=Bun.spawn([exe,'node',...args], {
    env:{...process.env,HOME:home,USERPROFILE:home,LOCALAPPDATA:home,XDG_CONFIG_HOME:join(home,'.config')},
    stdin:'pipe',stdout:'pipe',stderr:'pipe',timeout,
  })
  if (input) proc.stdin.write(input)
  proc.stdin.end()
  const [code,out,err] = await Promise.all([proc.exited,new Response(proc.stdout).text(),new Response(proc.stderr).text()])
  return {code,out,err}
}
const admin=(op:string,fields={})=>familyBinding(store,owner,{id,action:'familyAdmin',op,...fields})
async function enroll(){
  const {code} = await admin('start')
  const joining = cli(['join','--server',url,'--workdir',workdir,'--once','--name','node-test'],code+'\nyes\n')
  let pending
  for(let i=0;i<80;i++){
    pending=await admin('status')
    if(pending.state==='claimed')break
    await Bun.sleep(50)
  }
  if(pending.state!=='claimed')throw Error('claim failed: '+(await joining).err)
  assert.equal(pending.workdir,workdir)
  await admin('approve',{binding:pending.binding,fingerprint:pending.fingerprint,ack:true})
  const result=await joining
  assert.equal(result.code,0,result.err)
  assert.ok(result.out.includes(pending.fingerprint))
  assert.ok(result.out.includes(workdir))
  assert.ok(result.out.includes('无沙箱隔离'))
  assert.ok(!result.out.includes(code))
  if(process.platform!=='win32')assert.equal(statSync(state).mode&0o777,0o600)
  const status=await cli(['status'])
  assert.equal(status.code,0,status.err)
  assert.match(status.out,/online/)
  assert.ok(status.out.includes(workdir))
  const json = JSON.parse((await cli(['status','--json'])).out)
  assert.equal(json.fingerprint,pending.fingerprint)
  assert.equal(json.workdir,workdir)
  assert.equal(typeof json.lastSeen,'number')
  assert.equal(json.name,'node-test')
  assert.equal((await admin('status')).state,'online')
  console.log('pairing, approval and authenticated heartbeat passed')
  return pending.binding
}
try{
  const invite = await admin('start')
  const cancelled = await cli(['join','--server',url,'--workdir',workdir,'--once'],invite.code+'\nno\n')
  assert.equal(cancelled.code,1)
  assert.equal((await admin('status')).state,'empty')
  assert.equal(existsSync(state),false)
  console.log('local cancellation passed')
  await enroll()
  unavailable = true
  const before = requests
  const runner = cli(['run'],'',35000)
  for(let i=0;i<80 && requests===before;i++) await Bun.sleep(50)
  assert.equal(requests,before+1)
  assert.match((await cli(['service','status'])).out,/运行中/)
  assert.equal((await cli(['run'])).code,1)
  assert.equal(requests,before+1)
  assert.equal(existsSync(state),true)
  unavailable = false
  for(let i=0;i<290 && requests===before+1;i++) await Bun.sleep(100)
  assert.equal(requests,before+2)
  assert.equal((await admin('status')).state,'online')
  console.log('single runner and recovery after transient outage passed')
  const exit=await cli(['leave'])
  assert.equal(exit.code,0,exit.err)
  assert.equal((await runner).code,0)
  assert.equal((await admin('status')).state,'empty')
  assert.equal(existsSync(state),false)
  console.log('device-initiated removal passed')
  const binding = await enroll()
  await admin('revoke',{binding})
  assert.equal((await cli(['run'])).code,0)
  assert.equal(existsSync(state),false)
  assert.equal((await cli(['status'])).code,1)
  console.log('server revocation and local cleanup passed')
}finally{
  server.stop(true)
  rmSync(home,{recursive:true,force:true})
}
