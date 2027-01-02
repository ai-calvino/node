// Exercise the real CLI, Worker login handoff and membership logic without live credentials.
import assert from 'node:assert/strict'
import { mkdtempSync, realpathSync, rmSync, existsSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import app from '../../calvino-auth/index.ts'
import { members } from '../../calvino-auth/members.ts'
import { cleanLogins } from '../../calvino-auth/node-login.ts'

const site = 'https://ai.calvino.top'
const owner = 'a'.repeat(64)
const friend = 'b'.repeat(64)
const db = new Map<string, any>()
let alarm: number | null = null
const store = {
  async get(key: string) {
    return structuredClone(db.get(key))
  },
  async put(key: string | Record<string, unknown>, value?: unknown) {
    for (const [k, v] of Object.entries(typeof key === 'string' ? { [key]: value } : key))
      db.set(k, structuredClone(v))
  },
  async delete(key: string | string[]) {
    for (const k of [key].flat()) db.delete(k)
  },
  async list({ prefix, limit }) {
    return new Map(
      [...db]
        .filter(([k]) => k.startsWith(prefix))
        .sort()
        .slice(0, limit),
    )
  },
  async setAlarm(time: number) {
    alarm = time
  },
  async getAlarm() {
    return alarm
  },
}
const env = {
  SESSION_SECRET: 'test-only'.repeat(8),
  PR: 123,
  PREVIEW_KEY: 'fixture',
  PREVIEW_LOGIN: {
    async start() {
      return 'test-login'
    },
    async redeem(_pr, _key, nonce) {
      return { nonce, org: 'calvino', actor: 'calvino:' + owner, name: 'Alice <test>', ttl: 60 }
    },
  },
  ACCOUNTS: {
    getByName(name: string) {
      if (name === 'directory:' + owner) return { request: async () => ({ items: [] }) }
      assert.equal(name, 'membership:v1')
      return {
        async membership(user, form) {
          try {
            return await members(store, user, form)
          } catch (e) {
            return { message: e.message, status: e.status || 500 }
          }
        },
      }
    },
  },
  SANDBOX_SERVICE: {
    async invoke(action, { actor }) {
      assert.equal(action, 'rights')
      assert.equal(actor, 'calvino:' + owner)
      return { status: 200, data: { plan: 0, limits: [1, 1, 3] } }
    },
  },
}
const home = realpathSync(mkdtempSync(join(tmpdir(), 'calvino-login-')))
const exe = join(import.meta.dir, '../target/debug/calvino' + (process.platform === 'win32' ? '.exe' : ''))
const state = join(
  home,
  process.platform === 'win32'
    ? 'Calvino/Node/identity.dpapi'
    : process.platform === 'darwin'
      ? 'Library/Application Support/Calvino/Node/identity.json'
      : '.local/state/calvino-node/identity.json',
)
const visit = (path: string, init: RequestInit = {}) => app.fetch(new Request(site + path, init), env)
let started: string, token: string
let dropCreate = false
const server = Bun.serve({
  hostname: '127.0.0.1',
  port: 0,
  async fetch(req) {
    const path = new URL(req.url).pathname
    const body = await req.clone().json()
    const res = await visit(path, { method: req.method, headers: req.headers, body: await req.arrayBuffer() })
    if (body.op === 'start') {
      started = (await res.clone().json()).request
      token = req.headers.get('authorization')!
    }
    if (body.op === 'create' && res.ok && dropCreate) {
      dropCreate = false
      return new Response(null, { status: 503 })
    }
    return res
  },
})
const api = (op: string, auth = token, extra = {}) => {
  const body = JSON.stringify({ op, request: started, ...extra })
  return visit('/api/family/login', {
    method: 'POST',
    headers: {
      authorization: auth,
      'content-type': 'application/json',
      'content-length': String(body.length),
    },
    body,
  })
}
async function run(answer: string) {
  started = ''
  const proc = Bun.spawn(
    [
      exe,
      'login',
      '--no-browser',
      '--once',
      '--server',
      server.url.origin,
      '--space',
      '我的电脑',
      '--workdir',
      home,
    ],
    {
      env: { ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: home },
      stdin: 'pipe',
      stdout: 'pipe',
      stderr: 'pipe',
      timeout: 18000,
    },
  )
  proc.stdin.write(answer + '\n')
  proc.stdin.end()
  for (let i = 0; i < 100 && !started && proc.exitCode === null; i++) await Bun.sleep(30)
  assert.ok(started, proc.exitCode === null ? 'CLI did not start' : await new Response(proc.stderr).text())
  const path = '/node/login/' + started
  const redirect = await visit(path)
  assert.equal(redirect.status, 303)
  const challenge = await visit(redirect.headers.get('location')!)
  const complete = await visit('/complete?ticket=test', {
    headers: { cookie: challenge.headers.get('set-cookie')!.split(';')[0] },
  })
  assert.equal(complete.headers.get('location'), path)
  const cookie = complete.headers
    .getSetCookie()
    .find((s) => s.startsWith('__Host-ai='))!
    .split(';')[0]
  const html = await (await visit(path, { headers: { cookie } })).text()
  assert.ok(html.includes('Alice &lt;test&gt;') && html.includes('我的电脑') && html.includes('没有沙箱隔离'))
  assert.ok(!html.includes(token.slice(7)))
  const confirm = (origin: string, body: string) =>
    visit(path, {
      method: 'POST',
      headers: {
        cookie,
        origin,
        'content-type': 'application/x-www-form-urlencoded',
        'content-length': String(body.length),
      },
      body,
    })
  assert.equal((await confirm('https://other.invalid', 'ack=yes')).status, 403)
  assert.equal((await confirm(site, '')).status, 403)
  assert.equal((await api('create', token, { ack: true })).status, 403)
  assert.equal((await confirm(site, 'ack=yes')).status, 200)
  assert.equal((await confirm(site, 'ack=yes')).status, 409)
  assert.equal((await api('status', 'Bearer ' + 'c'.repeat(64))).status, 403)
  assert.equal((await api('create', token, { owner: friend })).status, 403)
  const [code, out, err] = await Promise.all([
    proc.exited,
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ])
  assert.ok(!out.includes(token.slice(7)) && !err.includes(token.slice(7)))
  assert.ok(out.includes(server.url.origin + path))
  return { code, out, err }
}
try {
  assert.equal((await run('no')).code, 1)
  assert.equal(db.has('index:' + owner), false)
  assert.equal(existsSync(state), false)
  assert.equal((await api('status')).status, 410)
  console.log('browser login, consent, owner binding and local cancellation passed')
  dropCreate = true
  const result = await run('yes')
  assert.equal(result.code, 0, result.err)
  const [id] = db.get('index:' + owner)
  assert.ok(result.out.includes('/s/' + id + '/settings/members'))
  assert.equal(db.get('room:' + id).owner, owner)
  assert.equal(db.get('room:' + id).mode, 'family')
  assert.equal(db.get('room:' + id).people.length, 1)
  assert.ok(db.get('family:' + id).lastSeen)
  const retry = await api('create', token, { ack: true, owner: friend })
  assert.equal((await retry.json()).id, id)
  assert.deepEqual(db.get('index:' + owner), [id])
  const invite = await members(store, owner, { action: 'invite', id })
  await members(store, friend, { action: 'join', token: invite.token, plan: 0 })
  assert.equal((await members(store, friend, { action: 'access', id })).room.owner, false)
  console.log('single space, first heartbeat, idempotence and invitation passed')
  const leave = Bun.spawn([exe, 'node', 'leave'], {
    env: { ...process.env, HOME: home, LOCALAPPDATA: home, USERPROFILE: home },
  })
  assert.equal(await leave.exited, 0)
  assert.equal((await api('create', token, { ack: true })).status, 403)
  const full = await run('yes')
  assert.equal(full.code, 1)
  assert.ok(full.err.includes('名额'))
  assert.deepEqual(db.get('index:' + owner), [id])
  assert.equal(existsSync(state), false)
  db.get('nodeLogin:' + started).expires = Date.now() - 1
  assert.equal((await api('status')).status, 410)
  db.set('nodeLogin:1000000000000-expired', {})
  await cleanLogins(store)
  assert.ok(!db.has('nodeLogin:1000000000000-expired'))
  console.log('revocation, capacity and expiry passed')
} finally {
  server.stop(true)
  rmSync(home, { recursive: true, force: true })
}
