// Real Workbench product test for the macro extensions.
// Requires a fresh Windows debug build, the two packed macro archives, and the
// packed conformance fixture (for its test-only slow macro action).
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
const slowPackage = path.join(root, 'dist', 'packages', 'test.conformance.rmtpkg')
for (const file of [exe, macroPackage, basicPackage, slowPackage]) {
  if (!existsSync(file)) throw new Error(`Missing ${file}. Build Workbench and run npm run build:macro plus npm run build:conformance first.`)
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

async function launch({ home, port, reset, args = [] }) {
  if (reset) {
    await rm(home, { recursive: true, force: true })
    await mkdir(home, { recursive: true })
  } else {
    await mkdir(home, { recursive: true })
  }
  const child = spawn(exe, args, {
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

async function valueOf(client, selector) {
  return client.eval(`document.querySelector(${JSON.stringify(selector)})?.value ?? null`)
}

async function waitValue(client, selector, expected, label = `${selector} value`, timeout = 8000) {
  await client.wait(`document.querySelector(${JSON.stringify(selector)})?.value === ${JSON.stringify(expected)}`, { timeout, label })
}

async function clickRole(client, role, { enabled = true } = {}) {
  await client.wait(`(() => {
    const el = document.querySelector('[data-role="${role}"]');
    return !!el && ${enabled ? '!el.disabled' : 'true'};
  })()`, { label: `${role} clickable` })
  await client.eval(`document.querySelector('[data-role="${role}"]').click(); true`)
}

async function installPackage(app, file, id) {
  for (let attempt = 0; attempt < 6; attempt++) {
    await app.main.wait(`(() => {
      const button = [...document.querySelectorAll('.package-tools button')].find(item => item.innerText.includes('安装扩展包'));
      return !!button && !button.disabled;
    })()`, { label: 'install button enabled' })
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

async function openPalette(app, filter) {
  await app.main.eval(`document.querySelector('.command-center').click(); true`)
  await app.main.wait(`!!document.querySelector('dialog[open] input')`, { label: 'command palette' })
  await setValue(app.main, 'dialog[open] input', filter)
  await sleep(250)
}

async function runPalette(app, filter, caption) {
  await openPalette(app, filter)
  const found = await app.main.eval(`(() => {
    const target = [...document.querySelectorAll('dialog[open] button')].find(item => item.querySelector('.caption')?.textContent === ${JSON.stringify(caption)} || item.innerText.trim() === ${JSON.stringify(caption)});
    if (!target) return false;
    target.click();
    return true;
  })()`)
  assert.equal(found, true, `palette command ${caption}`)
  await sleep(300)
}

async function connectMacroPage(app, { expectActions = 5 } = {}) {
  let target = (await getTargets(app.port)).find(item => item.type === 'iframe' && item.url.includes('rmtui.localhost'))
  if (!target) {
    await runPalette(app, '宏', '宏')
    target = await waitTarget(app.port, item => item.type === 'iframe' && item.url.includes('rmtui.localhost'))
  }
  const frame = await Cdp.open(target.webSocketDebuggerUrl)
  await frame.wait(`document.body.innerText.includes('我的宏') && document.querySelectorAll('[data-role="add-select"] option').length >= ${expectActions}`, { timeout: 20000, label: 'macro UI with actions' })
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

async function waitDirty(frame, dirty = true) {
  await frame.wait(`${dirty ? '' : '!'}document.querySelector('[data-role="dirty"]')?.classList.contains('dirty')`, { label: dirty ? 'draft dirty' : 'draft clean' })
}

async function waitRunOutput(frame, expected) {
  await frame.wait(`(() => {
    const output = document.querySelector('[data-role="run-output"]');
    const run = document.querySelector('[data-role="run"]');
    return output && !output.classList.contains('placeholder') && output.textContent === ${JSON.stringify(expected)} && run && !run.disabled;
  })()`, { timeout: 15000, label: `run output ${expected}` })
}

async function selectMacro(frame, name) {
  const clicked = await frame.eval(`(() => {
    const button = [...document.querySelectorAll('button.macro-item')].find(item => item.querySelector('.name')?.textContent.includes(${JSON.stringify(name)}));
    if (!button) return false;
    button.click();
    return true;
  })()`)
  assert.equal(clicked, true, `select macro ${name}`)
  await frame.wait(`document.querySelector('button.macro-item.selected .name')?.textContent.includes(${JSON.stringify(name)})`, { label: `selected ${name}` })
  await frame.wait(`!document.querySelector('dialog[open]')`, { label: 'macro selection settled' })
}

async function chooseMacroDialog(frame, action) {
  await frame.wait(`!!document.querySelector('dialog[open] [data-dialog-action="${action}"]')`, { label: `macro dialog ${action}` })
  const clicked = await frame.eval(`(() => {
    const button = document.querySelector('dialog[open] [data-dialog-action="${action}"]');
    if (!button) return false;
    button.click();
    return true;
  })()`)
  assert.equal(clicked, true, `macro dialog action ${action}`)
  await frame.wait(`!document.querySelector('dialog[open]')`, { label: `macro dialog ${action} closed` })
}

async function closeMacroTab(app, choice) {
  await runPalette(app, '关闭', '关闭')
  await app.main.wait(`!!document.querySelector('dialog[open]') && document.querySelector('dialog[open]').innerText.includes('未保存')`, { timeout: 5000, label: 'dirty close dialog' })
  const chosen = await app.main.eval(`(() => {
    const target = [...document.querySelectorAll('dialog[open] button')].find(item => item.innerText.trim() === ${JSON.stringify(choice)});
    if (!target) return false;
    target.click();
    return true;
  })()`)
  assert.equal(chosen, true, `workbench dialog choice ${choice}`)
  await sleep(650)
}

async function waitNoIframe(app, timeout = 8000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const exists = (await getTargets(app.port)).some(item => item.type === 'iframe' && item.url.includes('rmtui.localhost'))
    if (!exists) return
    await sleep(150)
  }
  throw new Error('iframe target still exists')
}

const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-macro-e2e-'))
const screenshotDir = path.join(root, 'dist', 'screenshots')
await mkdir(screenshotDir, { recursive: true })
let app
let second
let frame
let frame2
try {
  app = await launch({ home, port: 9341, reset: true })
  if (!(await app.main.eval(`!!document.querySelector('.package-tools button')`))) {
    await app.main.eval(`document.querySelector('button[data-command="extensions"]')?.click(); true`)
    await sleep(300)
  }
  await installPackage(app, basicPackage, 'rmt.macro.basic')
  await installPackage(app, macroPackage, 'rmt.macro')
  await enable(app, 'rmt.macro', { tickFirst: true })
  await enable(app, 'rmt.macro.basic')

  // Contributor-only commands must not pollute the workbench command palette.
  await openPalette(app, '转为大写')
  const paletteText = await app.main.eval(`document.querySelector('dialog[open]')?.innerText ?? ''`)
  assert.equal(paletteText.includes('转为大写'), false, 'hidden action command must not appear in the command palette')
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'palette closed' })
  await openPalette(app, '保存宏')
  assert.equal(await app.main.eval(`[...document.querySelectorAll('dialog[open] button')].some(item => (item.querySelector('.caption')?.textContent ?? item.innerText).includes('保存宏'))`), false, 'internal macro commands stay out of the palette')
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'palette closed' })

  frame = await connectMacroPage(app)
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
  await clickRole(frame, 'run')
  await waitRunOutput(frame, 'DLROW OLLEH')
  await frame.wait(`document.querySelector('[data-role="run-state"]')?.textContent === '已完成'`, { label: 'run completed badge' })
  await clickRole(frame, 'save')
  await frame.wait(`!!document.querySelector('.notice.success') && document.querySelector('.macro-item.selected .name')?.textContent.includes('Greeting pipeline')`, { timeout: 15000, label: 'macro saved in UI' })
  await waitDirty(frame, false)
  const screenshot = await app.main.send('Page.captureScreenshot', { format: 'png' })
  if (screenshot.result?.data) await writeFile(path.join(screenshotDir, 'macro-workbench.png'), Buffer.from(screenshot.result.data, 'base64'))
  console.log('PASS first run: saved and executed through UI, completed task UI')

  // Undo/redo stays local and returns to a clean baseline when undoing back to saved.
  await setValue(frame, '[data-role="description"]', 'Temporary description')
  await waitDirty(frame)
  await clickRole(frame, 'undo')
  await waitValue(frame, '[data-role="description"]', 'Normalizes greetings')
  await waitDirty(frame, false)
  await clickRole(frame, 'redo')
  await waitValue(frame, '[data-role="description"]', 'Temporary description')
  await waitDirty(frame)
  await clickRole(frame, 'undo')
  await waitValue(frame, '[data-role="description"]', 'Normalizes greetings')
  await waitDirty(frame, false)
  console.log('PASS undo/redo returns to clean baseline')

  // Switching with unsaved changes asks Save / Discard / Cancel inside the product.
  await setValue(frame, '[data-role="description"]', 'Unsaved switch draft')
  await waitDirty(frame)
  await clickRole(frame, 'new')
  await chooseMacroDialog(frame, 'cancel')
  assert.equal(await valueOf(frame, '[data-role="description"]'), 'Unsaved switch draft')
  await waitDirty(frame)
  await clickRole(frame, 'new')
  await chooseMacroDialog(frame, 'save')
  await frame.wait(`document.querySelector('[data-role="editor-title"]')?.textContent === '新宏'`, { timeout: 10000, label: 'new draft after save' })
  await waitDirty(frame, false)
  await selectMacro(frame, 'Greeting pipeline')
  await waitValue(frame, '[data-role="description"]', 'Unsaved switch draft')
  await waitDirty(frame, false)

  // Dirty close: Cancel keeps page and draft, Discard drops draft, Save persists via surface.save.
  await setValue(frame, '[data-role="description"]', 'Close cancel draft')
  await waitDirty(frame)
  await closeMacroTab(app, '取消')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'cancel closed workbench dialog' })
  assert.ok((await getTargets(app.port)).some(item => item.type === 'iframe'), 'cancel keeps macro page open')
  assert.equal(await valueOf(frame, '[data-role="description"]'), 'Close cancel draft')
  await waitDirty(frame)

  await closeMacroTab(app, '放弃更改')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'discard closed workbench dialog' })
  frame.close()
  await waitNoIframe(app)
  frame = await connectMacroPage(app)
  await selectMacro(frame, 'Greeting pipeline')
  await waitValue(frame, '[data-role="description"]', 'Unsaved switch draft')
  await waitDirty(frame, false)

  await setValue(frame, '[data-role="description"]', 'Saved on close')
  await waitDirty(frame)
  await closeMacroTab(app, '保存')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'save closed workbench dialog' })
  frame.close()
  await waitNoIframe(app)
  frame = await connectMacroPage(app)
  await selectMacro(frame, 'Greeting pipeline')
  await waitValue(frame, '[data-role="description"]', 'Saved on close')
  await waitDirty(frame, false)
  console.log('PASS dirty close: cancel / discard / save through real workbench dialog')

  // Two windows share committed state; a clean window reloads, a dirty one gets a conflict instead of silent overwrite.
  second = await launch({ home, port: 9342, reset: false, args: ['--new-window'] })
  frame2 = await connectMacroPage(second)
  await selectMacro(frame2, 'Greeting pipeline')
  await waitValue(frame2, '[data-role="description"]', 'Saved on close')
  await setValue(frame2, '[data-role="description"]', 'Updated in window B')
  await clickRole(frame2, 'save')
  await frame2.wait(`!!document.querySelector('.notice.success')`, { timeout: 10000, label: 'window B saved' })
  await waitValue(frame, '[data-role="description"]', 'Updated in window B')
  await waitDirty(frame, false)

  await setValue(frame, '[data-role="description"]', 'Local draft A')
  await waitDirty(frame)
  await setValue(frame2, '[data-role="description"]', 'Saved in window B')
  await clickRole(frame2, 'save')
  await frame2.wait(`!!document.querySelector('.notice.success')`, { timeout: 10000, label: 'window B conflict save' })
  await frame.wait(`!!document.querySelector('[data-role="conflict"]')`, { timeout: 10000, label: 'window A conflict banner' })
  assert.equal(await valueOf(frame, '[data-role="description"]'), 'Local draft A', 'remote save must not overwrite dirty draft')
  await waitDirty(frame)

  // Save-on-close with a stale revision fails: the workbench must keep the page and draft open.
  await closeMacroTab(app, '保存')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { timeout: 5000, label: 'failed close save closes dialog' })
  assert.ok((await getTargets(app.port)).some(item => item.type === 'iframe'), 'failed close-save must keep the page open')
  assert.equal(await valueOf(frame, '[data-role="description"]'), 'Local draft A')
  await frame.wait(`!!document.querySelector('[data-role="conflict"]')`, { label: 'conflict survives failed close-save' })

  await clickRole(frame, 'conflict-reload')
  await waitValue(frame, '[data-role="description"]', 'Saved in window B')
  await waitDirty(frame, false)
  await frame.wait(`!document.querySelector('[data-role="conflict"]')`, { label: 'conflict cleared after reload' })

  // Explicit overwrite after a second remote save.
  await setValue(frame, '[data-role="description"]', 'Local overwrite A')
  await waitDirty(frame)
  await setValue(frame2, '[data-role="description"]', 'B overwrite again')
  await clickRole(frame2, 'save')
  await frame2.wait(`!!document.querySelector('.notice.success')`, { timeout: 10000, label: 'window B second save' })
  await frame.wait(`!!document.querySelector('[data-role="conflict"] [data-role="conflict-overwrite"]')`, { timeout: 10000, label: 'overwrite option visible' })
  await clickRole(frame, 'conflict-overwrite')
  await chooseMacroDialog(frame, 'overwrite')
  await frame.wait(`!!document.querySelector('.notice.success')`, { timeout: 10000, label: 'overwrite saved' })
  await waitValue(frame, '[data-role="description"]', 'Local overwrite A')
  await waitDirty(frame, false)
  await waitValue(frame2, '[data-role="description"]', 'Local overwrite A', 'window B reloaded overwrite', 10000)
  console.log('PASS two windows: broadcast reload, conflict banner, failed close-save kept open, explicit overwrite')

  // Remote deletion while dirty: local draft survives and can be saved as a new macro.
  await setValue(frame, '[data-role="description"]', 'Rescue draft A')
  await waitDirty(frame)
  await clickRole(frame2, 'delete')
  await chooseMacroDialog(frame2, 'delete')
  await frame.wait(`document.querySelector('#app')?.dataset.conflict === 'deleted' && !!document.querySelector('[data-role="conflict"]')`, { timeout: 10000, label: 'deleted conflict in window A' })
  assert.equal(await valueOf(frame, '[data-role="description"]'), 'Rescue draft A')
  await clickRole(frame, 'conflict-copy')
  await frame.wait(`!!document.querySelector('.notice.success') && !document.querySelector('[data-role="conflict"]')`, { timeout: 10000, label: 'saved deleted draft as copy' })
  await waitValue(frame, '[data-role="name"]', 'Greeting pipeline')
  await waitValue(frame, '[data-role="description"]', 'Rescue draft A')
  await waitDirty(frame, false)
  console.log('PASS remote delete: dirty draft rescued as new macro')

  // Install the test-only slow action extension afterwards: this also proves
  // registry.changed refreshes an already open macro editor's action catalog.
  if (!(await app.main.eval(`!!document.querySelector('.package-tools button')`))) {
    await app.main.eval(`document.querySelector('button[data-command="extensions"]')?.click(); true`)
    await sleep(300)
  }
  await installPackage(app, slowPackage, 'test.conformance')
  await enable(app, 'test.conformance', { tickFirst: true })
  await frame.wait(`document.querySelectorAll('[data-role="add-select"] option').length >= 6`, { timeout: 15000, label: 'catalog broadcast added slow test action' })

  // Long-running macro task: progress is visible, cancel stops before the next action, then a full run completes.
  await clickRole(frame, 'new')
  await frame.wait(`document.querySelector('[data-role="editor-title"]')?.textContent === '新宏'`, { label: 'new draft for slow macro' })
  await setValue(frame, '[data-role="name"]', 'Slow macro')
  await addAction(frame, 'test.conformance.action.slow')
  await addAction(frame, 'rmt.macro.basic.action.uppercase')
  await clickRole(frame, 'save')
  await frame.wait(`!!document.querySelector('.notice.success') && document.querySelector('.macro-item.selected .name')?.textContent.includes('Slow macro')`, { timeout: 15000, label: 'slow macro saved' })
  await setValue(frame, '[data-role="run-input"]', 'hello')
  await clickRole(frame, 'run')
  await frame.wait(`document.querySelector('[data-role="run-state"]')?.textContent === '运行中' && document.querySelector('[data-role="run-progress"]')?.textContent.includes('慢速测试动作')`, { timeout: 10000, label: 'slow run progress visible' })
  await clickRole(frame, 'run-cancel')
  await frame.wait(`document.querySelector('[data-role="run-state"]')?.textContent === '已取消'`, { timeout: 10000, label: 'run cancelled in UI' })
  await frame.wait(`document.querySelector('[data-role="run-error"]')?.textContent.includes('运行已取消')`, { label: 'cancelled message visible' })
  assert.equal(await frame.eval(`document.querySelector('[data-role="run-output"]').classList.contains('placeholder')`), true, 'cancelled run does not show a fake output')
  await clickRole(frame, 'run')
  await waitRunOutput(frame, 'HELLO')
  await frame.wait(`document.querySelector('[data-role="run-state"]')?.textContent === '已完成'`, { timeout: 10000, label: 'slow macro full run completed' })
  console.log('PASS task UI: step progress visible, cancel stops run, subsequent full run completes')

  frame2.close()
  await second.close(true)
  second = undefined
  frame2 = undefined
  frame.close()
  await app.close(true)
  app = undefined
  frame = undefined

  // Restart restores the persisted copy and the slow macro, and actions still run.
  app = await launch({ home, port: 9343, reset: false })
  frame = await connectMacroPage(app, { expectActions: 6 })
  await frame.wait(`[...document.querySelectorAll('button.macro-item .name')].some(item => item.textContent.includes('Greeting pipeline')) && [...document.querySelectorAll('button.macro-item .name')].some(item => item.textContent.includes('Slow macro'))`, { timeout: 15000, label: 'persisted macros after restart' })
  await selectMacro(frame, 'Greeting pipeline')
  await waitValue(frame, '[data-role="description"]', 'Rescue draft A')
  assert.equal(await frame.eval(`document.querySelectorAll('.step').length`), 4)
  await setValue(frame, '[data-role="run-input"]', '  ab cd  ')
  await clickRole(frame, 'run')
  await waitRunOutput(frame, 'DC BA')
  console.log('PASS restart: rescued copy and slow macro persisted; contributed actions still run')
} catch (error) {
  console.error('E2E FAILED:', error)
  if (app) console.error('workbench logs:', JSON.stringify(app.logs))
  for (const [label, client] of [['main', app?.main], ['macro', frame], ['window B', frame2]]) {
    if (!client) continue
    try {
      const text = await client.eval(`document.body.innerText.slice(-1400)`)
      console.error(`${label} tail:`, text)
    } catch {}
  }
  process.exitCode = 1
} finally {
  try { frame2?.close() } catch {}
  try { await second?.close(false) } catch {}
  try { frame?.close() } catch {}
  try { await app?.close(false) } catch {}
  await rm(home, { recursive: true, force: true }).catch(() => {})
}
