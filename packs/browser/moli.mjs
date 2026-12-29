import childProcess from 'node:child_process'
import http from 'node:http'
import {tmpdir} from 'node:os'
import {createInterface} from 'node:readline'
import {json} from 'node:stream/consumers'
import {fileURLToPath} from 'node:url'
import {stripVTControlCharacters} from 'node:util'

const executable = fileURLToPath(new URL('./bin/moli.exe', import.meta.url))

// Moli 1.1.37 reports the OS-assigned port after bind. Only trust this child's
// startup message. Never probe a default port or attach to an existing browser.
function listeningPort(child) {
  const lines = createInterface({input:child.stderr})
  return new Promise((resolve, reject) => {
    child.once('error', reject)
    lines.once('error', reject)
    child.once('close', () => reject(new Error('Moli exited during startup')))
    lines.on('line', line => {
      const match = stripVTControlCharacters(line).match(/\bprotocol server listening addr=127\.0\.0\.1:(\d{1,5})\s*$/)
      const port = Number(match?.[1])
      if (port > 0 && port <= 65535) resolve(port)
    })
  }).finally(() => {
    lines.close()
    child.stderr.resume()
  })
}

// Playwright's HTTP discovery can use environment proxies and redirects.
// Discover directly on loopback and accept only this Moli listener's socket.
async function debuggerSocket(port, signal) {
  const response = await new Promise((resolve, reject) => {
    http.get({host:'127.0.0.1', port, path:'/json/version', agent:false, signal}, resolve).on('error', reject)
  })
  if (response.statusCode !== 200) {
    response.destroy()
    throw new Error('Moli discovery failed')
  }
  const info = await json(response)
  const endpoint = info.webSocketDebuggerUrl
  const prefix = 'ws://127.0.0.1:' + port + '/devtools/browser/'
  if (!info['Moli-Version'] || typeof endpoint !== 'string' || !endpoint.startsWith(prefix) ||
      !/^[0-9a-f-]+$/i.test(endpoint.slice(prefix.length))) throw new Error('Invalid Moli endpoint')
  return endpoint
}

export async function launchMoli(chromium, timeout = 10000) {
  // BrowserSession owns and removes this unique temporary directory.
  const dir = tmpdir()
  const child = childProcess.spawn(executable, [
    'serve', '--host', '127.0.0.1', '--port', '0', '--realtime', '--image', '--font', '--block-host-file-access'
  ], {
    cwd:dir, windowsHide:true, stdio:['ignore', 'ignore', 'pipe'],
    env:{
      SystemRoot:process.env.SystemRoot, USERPROFILE:dir, HOME:dir, APPDATA:dir,
      LOCALAPPDATA:dir, TEMP:dir, TMP:dir, TMPDIR:dir
    }
  })
  const running = () => child.pid && !child.killed && child.exitCode === null && child.signalCode === null
  const stop = () => { if (running()) child.kill() }
  process.once('exit', stop)
  const closed = new Promise(resolve => child.once('close', () => {
    process.off('exit', stop)
    resolve()
  }))
  const discovery = new AbortController()
  let timer
  const expired = new Promise((_, reject) => {
    timer = setTimeout(() => reject(Object.assign(new Error(), {name:'TimeoutError'})), timeout)
  })
  try {
    const port = await Promise.race([listeningPort(child), expired])
    const endpoint = await Promise.race([debuggerSocket(port, discovery.signal), expired])
    if (!running()) throw new Error('Moli exited during discovery')
    const browser = await Promise.race([
      chromium.connectOverCDP(endpoint, {timeout, artifactsDir:dir}), expired
    ])
    browser.once('disconnected', stop)
    if (!running() || !browser.isConnected()) throw new Error('Moli disconnected during startup')
    // Closing a CDP browser only disconnects Playwright. Terminate our private
    // server too and wait for its file handles before the session removes dir.
    const close = browser.close.bind(browser)
    browser.close = async (...args) => {
      stop()
      try { await close(...args) }
      finally { await closed }
    }
    return browser
  } catch (error) {
    discovery.abort()
    stop()
    await closed
    throw error
  } finally {
    clearTimeout(timer)
  }
}
