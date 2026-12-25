// Real Workbench smoke test for the macro product extensions.
// Requires a fresh Windows debug build and the two packed extension archives.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { root } from './harness.mjs'

if (process.platform !== 'win32') {
  console.log('SKIP: real-host UI validation currently targets Windows only.')
  process.exit(0)
}

const exe = process.env.RMT_WORKBENCH_EXE || path.join(root, 'target', 'debug', 'rmt-workbench.exe')
const macroPackage = path.join(root, 'dist', 'packages', 'rmt.macro.rmtpkg')
const basicPackage = path.join(root, 'dist', 'packages', 'rmt.macro.basic.rmtpkg')
for (const file of [exe, macroPackage, basicPackage]) {
  if (!existsSync(file)) throw new Error(`Missing ${file}. Build Workbench and run npm run build first.`)
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

async function getTargets(port) {
  try {
    const response = await fetch(`http://127.0.0.1:${port}/json`)
    return await response.json()
  } catch {
    return []
  }
}

async function waitTarget(port, predicate, timeout = 15000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const target = (await getTargets(port)).find(predicate)
    if (target) return target
    await sleep(150)
  }
  throw new Error('Timed out waiting for WebView2 target')
}

class Cdp {
  static async open(wsUrl) {
    const client = new Cdp(wsUrl)
    await client.connect()
    return client
  }

  constructor(wsUrl) {
    this.wsUrl = wsUrl
    this.serial = 0
    this.pending = new Map()
    this.closed = false
  }

  async connect() {
    this.ws = new WebSocket(this.wsUrl)
    await new Promise((resolve, reject) => {
      this.ws.onopen = resolve
      this.ws.onerror = () => reject(new Error('WebSocket connection failed'))
    })
    this.ws.onmessage = event => {
      const message = JSON.parse(event.data)
      if (message.id === undefined) return
      const waiter = this.pending.get(message.id)
      if (waiter) {
        this.pending.delete(message.id)
        waiter(message)
      }
    }
    this.ws.onclose = () => {
      this.closed = true
      for (const waiter of this.pending.values()) waiter({ error: { message: 'connection closed' } })
      this.pending.clear()
    }
  }

  send(method, params = {}) {
    if (this.closed) return Promise.reject(new Error('CDP connection closed'))
    const id = ++this.serial
    const promise = new Promise(resolve => this.pending.set(id, resolve))
    this.ws.send(JSON.stringify({ id, method, params }))
    return promise
  }

  async eval(expression) {
    const response = await this.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
    const details = response.result?.exceptionDetails
    if (details) {
      const message = details.exception?.description ?? details.text ?? 'evaluation failed'
      throw new Error(message)
    }
    return response.result?.result?.value
  }

  async wait(expression, { timeout = 15000, label = expression } = {}) {
    const started = Date.now()
    let last
    while (Date.now() - started < timeout) {
      try {
        last = await this.eval(expression)
        if (last) return last
      } catch (error) {
        last = error.message
      }
      await sleep(120)
    }
    throw new Error(`Timed out waiting for ${label}; last=${JSON.stringify(last)}`)
  }

  close() {
    try { this.ws?.close() } catch {}
    this.closed = true
  }
}

async function launch({ home, port, reset }) {
  if (reset) {
    await rm(home, { recursive: true, force: true })
    await mkdir(home, { recursive: true })
  } else {
    await mkdir(home, { recursive: true })
  }
  const child = spawn(exe, [], {
    cwd: root,
    env: {
      ...process.env,
      RMT_WORKBENCH_HOME: home,
      RMT_WORKBENCH_TRACE: '1',
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  const logs = { stdout: '', stderr: '' }
  child.stdout.on('data', chunk => { logs.stdout += chunk })
  child.stderr.on('data', chunk => { logs.stderr += chunk })
  const exit = new Promise(resolve => child.once('exit', (code, signal) => resolve({ code, signal })))
  let main
  try {
    const target = await waitTarget(port, item => item.type === 'page' && item.url.includes('rmt.localhost'))
    main = await Cdp.open(target.webSocketDebuggerUrl)
    await main.wait(`document.documentElement.dataset.ready === 'true'`, { timeout: 20000, label: 'workbench ready' })
  } catch (error) {
    child.kill()
    throw new Error(`${error.message}\nlogs=${JSON.stringify(logs)}`)
  }
  return {
    child, logs, main, port, home, exit,
    async close(graceful = true) {
      try {
        if (graceful && !main.closed) await Promise.race([main.eval('window.rmtClose?.(); true'), sleep(1500)])
      } catch {
        // Window/socket can close while the command is in flight.
      }
      const ended = await Promise.race([exit, sleep(4000).then(() => null)])
      if (ended === null) {
        spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' })
        await Promise.race([exit, sleep(3000)])
      }
      main.close()
      return ended
    },
  }
}

async function setValue(client, selector, value, kind = 'input') {
  return client.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) throw new Error('missing element ${selector.replaceAll("'", "")}');
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype
      : el.tagName === 'SELECT' ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event(${JSON.stringify(kind)}, { bubbles: true }));
    return el.value;
  })()`)
}

async function installPackage(app, file, id) {
  for (let attempt = 0; attempt < 6; attempt++) {
    await app.main.wait(`(() => {
      const button = [...document.querySelectorAll('.package-tools button')].find(item => item.innerText.includes('安装扩展包'));
      return !!button && !button.disabled;
    })()`, { label: 'install button enabled' })
    // A background package refresh can start between the DOM being painted and
    // the click being dispatched. The click is then intentionally ignored by
    // Commands.can(); retry like a human would after a short pause.
    await sleep(250)
    await app.main.eval(`(() => {
      if (!window.__rmtOriginalInputClick) {
        window.__rmtOriginalInputClick = HTMLInputElement.prototype.click;
        HTMLInputElement.prototype.click = function () {
          if (this.type === 'file') {
            this.id = 'rmt-e2e-file';
            this.style.display = 'none';
            document.body.appendChild(this);
            window.__rmtPickInput = this;
            return;
          }
          return window.__rmtOriginalInputClick.call(this);
        };
      }
      document.getElementById('rmt-e2e-file')?.remove();
      window.__rmtPickInput = null;
      const button = [...document.querySelectorAll('.package-tools button')].find(item => item.innerText.includes('安装扩展包'));
      if (button) button.click();
      return true;
    })()`)
    try {
      await app.main.wait('!!window.__rmtPickInput', { timeout: 1200, label: 'package file input' })
    } catch {
      continue
    }
    const document = await app.main.send('DOM.getDocument', { depth: 1 })
    const query = await app.main.send('DOM.querySelector', { nodeId: document.result.root.nodeId, selector: '#rmt-e2e-file' })
    await app.main.send('DOM.setFileInputFiles', { nodeId: query.result.nodeId, files: [file] })
    await app.main.eval(`window.__rmtPickInput.dispatchEvent(new Event('change', { bubbles: true })); true`)
    await app.main.wait(`!!document.querySelector('[data-package="${id}"]')`, { timeout: 30000, label: `installed ${id}` })
    await sleep(500)
    return
  }
  throw new Error(`could not open the install picker for ${id}`)
}

async function packageAction(app, id, label) {
  await app.main.wait(`(() => {
    const row = document.querySelector('[data-package="${id}"]');
    if (!row) return false;
    const button = [...row.querySelectorAll('button')].find(item => item.innerText.trim() === ${JSON.stringify(label)});
    return !!button && !button.disabled;
  })()`, { label: `${id} ${label} button enabled` })
  const result = await app.main.eval(`(() => {
    const row = document.querySelector('[data-package="${id}"]');
    if (!row) return 'row missing';
    const button = [...row.querySelectorAll('button')].find(item => item.innerText.trim() === ${JSON.stringify(label)});
    if (!button) return 'button missing: ' + [...row.querySelectorAll('button')].map(item => item.innerText.trim()).join(',');
    button.click();
    return 'ok';
  })()`)
  assert.equal(result, 'ok', `${id} ${label}`)
  await sleep(350)
}

async function confirmDialog(app, { tickFirst = false } = {}) {
  await app.main.wait(`!!document.querySelector('dialog[open]')`, { label: 'confirmation dialog' })
  if (tickFirst) {
    const checked = await app.main.eval(`(() => {
      const box = document.querySelector('dialog[open] input[type=checkbox]');
      if (!box) return false;
      if (!box.checked) box.click();
      return box.checked;
    })()`)
    assert.equal(checked, true, 'storage permission checkbox')
  }
  const clicked = await app.main.eval(`(() => {
    const button = [...document.querySelectorAll('dialog[open] button')].find(item => item.innerText.trim() === '确定');
    if (!button) return false;
    button.click();
    return true;
  })()`)
  assert.equal(clicked, true, 'confirm button')
}

async function enable(app, id, { tickFirst = false } = {}) {
  for (let attempt = 0; attempt < 6; attempt++) {
    const enabled = await app.main.eval(`(() => {
      const row = document.querySelector('[data-package="${id}"]');
      return !!row && [...row.querySelectorAll('button')].some(item => item.innerText.trim() === '禁用');
    })()`)
    if (enabled) return
    await packageAction(app, id, '启用')
    try {
      await app.main.wait(`!!document.querySelector('dialog[open]')`, { timeout: 1600, label: 'enable dialog' })
    } catch {
      await sleep(300)
      continue
    }
    await confirmDialog(app, { tickFirst })
    try {
      await app.main.wait(`(() => {
        const row = document.querySelector('[data-package="${id}"]');
        return !!row && [...row.querySelectorAll('button')].some(item => item.innerText.trim() === '禁用');
      })()`, { timeout: 4000, label: `enabled ${id}` })
      await sleep(300)
      return
    } catch {
      await sleep(350)
    }
  }
  throw new Error(`could not enable ${id} after retries`)
}

async function connectMacroPage(app) {
  let target = (await getTargets(app.port)).find(item => item.type === 'iframe' && item.url.includes('rmtui.localhost'))
  if (!target) {
    await app.main.eval(`document.querySelector('.command-center').click(); true`)
    await app.main.wait(`!!document.querySelector('dialog[open] input')`, { label: 'command palette' })
    await setValue(app.main, 'dialog[open] input', '宏')
    await app.main.wait(`[...document.querySelectorAll('dialog[open] button')].some(item => item.innerText.trim() === '宏')`, { label: 'macro page command' })
    await app.main.eval(`(() => {
      const button = [...document.querySelectorAll('dialog[open] button')].find(item => item.innerText.trim() === '宏');
      button.click();
      return true;
    })()`)
    target = await waitTarget(app.port, item => item.type === 'iframe' && item.url.includes('rmtui.localhost'))
  }
  const frame = await Cdp.open(target.webSocketDebuggerUrl)
  await frame.wait(`document.body.innerText.includes('我的宏') && document.querySelectorAll('[data-role="add-select"] option').length >= 5`, { timeout: 20000, label: 'macro UI with actions' })
  return frame
}

async function addAction(frame, actionId) {
  const before = await frame.eval(`document.querySelectorAll('.step').length`)
  assert.equal(await frame.eval(`(() => {
    const select = document.querySelector('[data-role="add-select"]');
    select.value = ${JSON.stringify(actionId)};
    select.dispatchEvent(new Event('change', { bubbles: true }));
    return select.value;
  })()`), actionId)
  const clicked = await frame.eval(`(() => {
    const button = document.querySelector('[data-role="add-step"]');
    if (!button || button.disabled) return false;
    button.click();
    return true;
  })()`)
  assert.equal(clicked, true, `add action ${actionId}`)
  await frame.wait(`document.querySelectorAll('.step').length === ${before + 1}`, { label: `step count ${before + 1}` })
}

async function waitRunOutput(frame, expected) {
  await frame.wait(`(() => {
    const output = document.querySelector('[data-role="run-output"]');
    const run = document.querySelector('[data-role="run"]');
    return output && !output.classList.contains('placeholder') && output.textContent === ${JSON.stringify(expected)} && run && !run.disabled;
  })()`, { timeout: 15000, label: `run output ${expected}` })
}

const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-macro-e2e-'))
const screenshotDir = path.join(root, 'dist', 'screenshots')
await mkdir(screenshotDir, { recursive: true })
let app
let frame
try {
  app = await launch({ home, port: 9341, reset: true })
  await app.main.eval(`document.querySelector('button[data-command="extensions"]')?.click(); true`)
  await sleep(300)
  await installPackage(app, basicPackage, 'rmt.macro.basic')
  await installPackage(app, macroPackage, 'rmt.macro')
  await enable(app, 'rmt.macro', { tickFirst: true })
  await enable(app, 'rmt.macro.basic')

  // Contributor-only commands must not pollute the workbench command palette.
  await app.main.eval(`document.querySelector('.command-center').click(); true`)
  await app.main.wait(`!!document.querySelector('dialog[open] input')`, { label: 'palette for hidden-command check' })
  await setValue(app.main, 'dialog[open] input', '转为大写')
  await sleep(250)
  const paletteText = await app.main.eval(`document.querySelector('dialog[open]')?.innerText ?? ''`)
  assert.equal(paletteText.includes('转为大写'), false, 'hidden action command must not appear in the command palette')
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'palette closed' })

  frame = await connectMacroPage(app)
  assert.equal(await frame.eval(`document.querySelector('[data-role="add-select"] option:checked')?.textContent`), '转为大写')
  await setValue(frame, '[data-role="name"]', 'Greeting pipeline')
  await setValue(frame, '[data-role="description"]', 'Normalizes greetings')
  for (const action of ['trim', 'collapse', 'uppercase', 'reverse']) {
    await addAction(frame, `rmt.macro.basic.action.${action}`)
  }
  assert.deepEqual(await frame.eval(`[...document.querySelectorAll('[data-role="step-select"]')].map(item => item.value)`), [
    'rmt.macro.basic.action.trim',
    'rmt.macro.basic.action.collapse',
    'rmt.macro.basic.action.uppercase',
    'rmt.macro.basic.action.reverse',
  ])
  await setValue(frame, '[data-role="run-input"]', '   hello\t\t world   ')
  await frame.eval(`document.querySelector('[data-role="run"]').click(); true`)
  await waitRunOutput(frame, 'DLROW OLLEH')
  await frame.eval(`document.querySelector('[data-role="save"]').click(); true`)
  await frame.wait(`!!document.querySelector('.notice.success') && document.querySelector('.macro-item.selected .name')?.textContent === 'Greeting pipeline'`, { timeout: 15000, label: 'macro saved in UI' })
  assert.equal(await frame.eval(`document.querySelector('.dirty-dot')?.classList.contains('dirty')`), false)
  const screenshot = await app.main.send('Page.captureScreenshot', { format: 'png' })
  if (screenshot.result?.data) await writeFile(path.join(screenshotDir, 'macro-workbench.png'), Buffer.from(screenshot.result.data, 'base64'))
  console.log('PASS first run: installed, permission granted, actions contributed, saved and executed through UI')

  frame.close()
  await app.close(true)
  app = undefined
  frame = undefined

  app = await launch({ home, port: 9342, reset: false })
  frame = await connectMacroPage(app)
  await frame.wait(`[...document.querySelectorAll('.macro-item .name')].some(item => item.textContent === 'Greeting pipeline')`, { timeout: 15000, label: 'persisted macro after restart' })
  assert.equal(await frame.eval(`document.querySelector('.macro-item.selected .name')?.textContent`), 'Greeting pipeline')
  assert.equal(await frame.eval(`document.querySelectorAll('[data-role="step-select"]').length`), 4)
  await setValue(frame, '[data-role="run-input"]', '  ab cd  ')
  await frame.eval(`document.querySelector('[data-role="run"]').click(); true`)
  await waitRunOutput(frame, 'DC BA')
  console.log('PASS second run: persisted macro restored and executed after Workbench restart')
} catch (error) {
  console.error('E2E FAILED:', error)
  if (app) console.error('workbench logs:', JSON.stringify(app.logs))
  if (app) {
    try {
      console.error('package rows:', await app.main.eval(`[...document.querySelectorAll('[data-package]')].map(row => row.innerText)`))
      console.error('open dialog:', await app.main.eval(`document.querySelector('dialog[open]')?.innerText ?? null`))
      console.error('notices:', await app.main.eval(`document.body.innerText.slice(-1200)`))
    } catch {}
  }
  process.exitCode = 1
} finally {
  try { frame?.close() } catch {}
  try { await app?.close(false) } catch {}
  await rm(home, { recursive: true, force: true }).catch(() => {})
}
