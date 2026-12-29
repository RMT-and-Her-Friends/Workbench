import test from 'node:test'
import assert from 'node:assert/strict'
import childProcess from 'node:child_process'
import {EventEmitter} from 'node:events'
import http from 'node:http'
import {tmpdir} from 'node:os'
import {PassThrough} from 'node:stream'
import {fileURLToPath} from 'node:url'
import {browserError, launchRuntime, RuntimeError} from './runtime.mjs'

test('browser failures preserve the stage and actual timeout status without reflecting browser data', () => {
  const privateData = 'https://private.invalid/?token=abc C:/private/profile secret'
  for (const [stage, key, timeout, diagnostic = ''] of [
    ['launch','launch_timeout',true], ['launch','launch_failed',false],
    ['tab','tab_timeout',true], ['tab','tab_failed',false],
    ['browser_open','navigation_timeout',true], ['browser_open','navigation_failed',false],
    ['browser_open','network_failed',false,'page.goto: net::ERR_CONNECTION_REFUSED at '],
    ['browser_open','certificate_failed',false,'page.goto: net::ERR_CERT_DATE_INVALID at '],
    ['action','action_timeout',true,'  - element is not visible\n  - click action done\n'],
    ['action','action_failed',false,'TimeoutError: ']
  ]) {
    const raw = new Error(diagnostic + privateData)
    if (timeout) raw.name = 'TimeoutError'
    const error = browserError(raw, stage)
    assert.equal(error.key, key)
    assert.equal(error.timeout, timeout)
    assert.doesNotMatch(error.message, /private|secret|token|ERR_|TimeoutError/)
  }
})

const options = {headless:true, chromiumSandbox:true, timeout:10000}
function simulate(available, preference = 'auto', installed) {
  const attempts = []
  const chromium = {
    async launch({channel, executablePath, ...settings}) {
      assert.deepEqual(settings, options)
      const name = executablePath ?? channel ?? 'shell'
      attempts.push(name)
      if (name === available) return attempts
      if (executablePath) throw Error('executable path unavailable')
      if (channel === 'msedge' || channel === 'chrome')
        throw Error("browserType.launch: Chromium distribution '" + name + "' is not found at ...")
      throw Error("browserType.launch: Executable doesn't exist at ...")
    }
  }
  return launchRuntime(chromium, options, preference, () => installed)
}

test('automatic selection uses Edge, Chrome, local Chromium or Playwright builds in order', async () => {
  assert.deepEqual(await simulate('msedge'), ['msedge'])
  assert.deepEqual(await simulate('chrome'), ['msedge','chrome'])
  assert.deepEqual(await simulate('installed', 'auto', 'installed'), ['msedge','chrome','installed'])
  assert.deepEqual(await simulate('chromium'), ['msedge','chrome','chromium'])
  assert.deepEqual(await simulate('shell'), ['msedge','chrome','chromium','shell'])
  await assert.rejects(simulate('none'), /未找到可用浏览器/)
})

test('pinning restricts selection and rejects arbitrary executable paths', async () => {
  assert.deepEqual(await simulate('chrome','chrome'), ['chrome'])
  assert.deepEqual(await simulate('shell','chromium'), ['chromium','shell'])
  await assert.rejects(simulate('chrome','msedge'), {key:'browser_missing'})
  await assert.rejects(simulate('other','C:/other.exe'), RuntimeError)
})

test('browser errors stop the launch without retries or reduced isolation', async () => {
  let attempts = 0
  await assert.rejects(launchRuntime({launch:async () => {
    attempts++
    throw Error('Sandbox startup failed')
  }}, options, 'auto'), /Sandbox startup failed/)
  assert.equal(attempts, 1)
})

test('headed Chromium keeps its window and sandbox and never tries a headless shell', async () => {
  const headed = {...options, headless:false}
  const attempts = []
  const chromium = {async launch(settings) {
    attempts.push(settings)
    throw Error("Executable doesn't exist at ...")
  }}
  await assert.rejects(launchRuntime(chromium, headed, 'chromium', () => undefined), {key:'browser_missing'})
  assert.deepEqual(attempts, [{...headed, channel:'chromium'}])
})

const socket = 'ws://127.0.0.1:60123/devtools/browser/1234-5678'
function fakeMoli(t, start, endpoint = socket) {
  const child = Object.assign(new EventEmitter(), {
    pid:123, exitCode:null, signalCode:null, stderr:new PassThrough(),
    kill() {
      assert.ok(!child.killed)
      child.killed = true
      setImmediate(() => {
        child.stderr.end()
        child.closed = true
        child.emit('close')
      })
    }
  })
  t.mock.method(childProcess, 'spawn', (exe, args, settings) => {
    assert.equal(exe, fileURLToPath(new URL('./bin/moli.exe', import.meta.url)))
    assert.deepEqual(args, ['serve','--host','127.0.0.1','--port','0','--realtime','--image','--font','--block-host-file-access'])
    assert.equal(settings.windowsHide, true)
    assert.equal(settings.cwd, tmpdir())
    const {SystemRoot, ...env} = settings.env
    assert.deepEqual(Object.keys(env).sort(), ['APPDATA','HOME','LOCALAPPDATA','TEMP','TMP','TMPDIR','USERPROFILE'])
    assert.ok(Object.values(env).every(dir => dir === tmpdir()))
    queueMicrotask(() => start(child))
    return child
  })
  t.mock.method(http, 'get', ({host, port, path, agent}, receive) => {
    assert.deepEqual({host, port, path, agent}, {host:'127.0.0.1', port:60123, path:'/json/version', agent:false})
    const response = new PassThrough()
    response.statusCode = 200
    receive(response)
    response.end(JSON.stringify({'Moli-Version':'1.1.37', webSocketDebuggerUrl:endpoint}))
    return new EventEmitter()
  })
  return child
}

function ready(child) {
  child.stderr.write('INFO protocol server listening addr=192.0.2.1:9222\n')
  child.stderr.write('INFO protocol server listening addr=127.0.0.1:0\n')
  child.stderr.write('INFO protocol server listening \x1b[3maddr\x1b[0m=127.0.')
  child.stderr.write('0.1:60123\n')
}

for (const headless of [true, false]) {
  test('Moli uses its private loopback listener and cleans up on ' + (headless ? 'close' : 'disconnect'), async t => {
    const child = fakeMoli(t, ready)
    const browser = Object.assign(new EventEmitter(), {
      isConnected:() => true,
      async close() { browser.emit('disconnected') }
    })
    const chromium = {async connectOverCDP(endpoint, settings) {
      assert.equal(endpoint, socket)
      assert.equal(settings.artifactsDir, tmpdir())
      assert.equal(settings.timeout, options.timeout)
      return browser
    }}
    const launched = await launchRuntime(chromium, {...options, headless, args:['--unsafe']}, 'moli')
    assert.equal(launched, browser)
    if (!headless) {
      browser.emit('disconnected')
      assert.ok(child.killed)
    }
    await launched.close()
    assert.ok(child.closed)
  })
}

test('a missing Moli executable is reported without attempting a native browser', async t => {
  fakeMoli(t, child => {
    child.pid = undefined
    child.emit('error', Object.assign(new Error(), {code:'ENOENT', syscall:'spawn moli.exe'}))
    child.emit('close')
  })
  await assert.rejects(launchRuntime({}, options, 'moli'), {key:'moli_missing'})
})

test('Moli tears down the server after a failed connection without leaking raw diagnostics', async t => {
  const child = fakeMoli(t, ready)
  const chromium = {async connectOverCDP() { throw Error('private data') }}
  await assert.rejects(launchRuntime(chromium, options, 'moli'), error => {
    assert.equal(error.key, 'launch_failed')
    assert.doesNotMatch(error.message, /private data/)
    return true
  })
  assert.ok(child.closed)
})

test('a stalled Moli cannot outlive the launch deadline', async t => {
  const child = fakeMoli(t, () => {})
  await assert.rejects(launchRuntime({}, {timeout:20}, 'moli'), {key:'launch_timeout', timeout:true})
  assert.ok(child.closed)
})

test('Moli rejects a debugger on a different listener before connecting', async t => {
  const child = fakeMoli(t, ready, socket.replace('60123', '9222'))
  const chromium = {connectOverCDP:t.mock.fn()}
  await assert.rejects(launchRuntime(chromium, options, 'moli'), {key:'launch_failed'})
  assert.equal(chromium.connectOverCDP.mock.callCount(), 0)
  assert.ok(child.closed)
})
