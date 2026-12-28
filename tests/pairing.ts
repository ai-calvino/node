// Local integration with a sibling calvino-auth checkout. No real accounts or external traffic.
import assert from 'node:assert/strict'
import { mkdtempSync, rmSync, statSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { familyRequest, familyBinding } from '../../calvino-auth/family.ts'

const id = 'private_' + crypto.randomUUID()
const owner = 'b'.repeat(64)
const db = new Map<string, unknown>([['room:' + id, {
  label: 'Demo', owner, active: true, people: [{user:owner}],
}]])
const store = {
  get: async (k:string) => structuredClone(db.get(k)),
  put: async (k:string,v:unknown) => db.set(k,structuredClone(v)),
  delete: async (k:string) => db.delete(k),
}
const env = {ACCOUNTS:{getByName: () => ({
  async membership(user,form) {
    try {return await familyBinding(store,user,form)}
    catch(e) {return {message:e.message,status:e.status || 500}}
  },
})}}
const home = mkdtempSync(join(tmpdir(),'calvino-node-'))
const server = Bun.serve({
  hostname:'127.0.0.1',port:0,
  fetch(req) {
    if(new URL(req.url).pathname!=='/api/family/node') return new Response(null,{status:404})
    return familyRequest(req,env,null)
  },
})
const url = server.url.origin
const exe = join(import.meta.dir,'../target/debug/calvino'+(process.platform==='win32'?'.exe':''))
const state = join(home,process.platform==='win32'?'Calvino/Node/identity.dpapi':process.platform==='darwin'?'Library/Application Support/Calvino/Node/identity.json':'.local/state/calvino-node/identity.json')
async function cli(args:string[],input=''){
  const proc=Bun.spawn([exe,'node',...args], {
    env:{...process.env,HOME:home,USERPROFILE:home,LOCALAPPDATA:home},
    stdin:'pipe',stdout:'pipe',stderr:'pipe',timeout:12000,
  })
  if (input) proc.stdin.write(input)
  proc.stdin.end()
  const [code,out,err] = await Promise.all([proc.exited,new Response(proc.stdout).text(),new Response(proc.stderr).text()])
  return {code,out,err}
}
const admin=(op:string,fields={})=>familyBinding(store,owner,{id,action:'familyAdmin',op,...fields})
async function enroll(){
  const {code} = await admin('start')
  const joining = cli(['join','--server',url,'--once','--name','linux-test'],code+'\nyes\n')
  let pending
  for(let i=0;i<80;i++){
    pending=await admin('status')
    if(pending.state==='claimed')break
    await Bun.sleep(50)
  }
  if(pending.state!=='claimed')throw Error('claim failed: '+(await joining).err)
  await admin('approve',{binding:pending.binding,fingerprint:pending.fingerprint})
  const result=await joining
  assert.equal(result.code,0,result.err)
  assert.ok(result.out.includes(pending.fingerprint))
  assert.ok(!result.out.includes(code))
  if(process.platform!=='win32')assert.equal(statSync(state).mode&0o777,0o600)
  const status=await cli(['status'])
  assert.equal(status.code,0,status.err)
  assert.match(status.out,/online/)
  assert.equal((await admin('status')).state,'online')
  console.log('pairing, approval and authenticated heartbeat passed')
  return pending.binding
}
try{
  await enroll()
  const exit=await cli(['leave'])
  assert.equal(exit.code,0,exit.err)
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
