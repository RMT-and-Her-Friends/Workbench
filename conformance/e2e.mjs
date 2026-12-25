// Real-host conformance for generic platform contracts. This uses a tiny
// non-product fixture extension installed into an isolated data directory.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { mkdir, mkdtemp, rm } from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
if (process.platform !== 'win32') {
  console.log('SKIP: conformance E2E currently targets Windows only.')
  process.exit(0)
}
const exe = process.env.RMT_WORKBENCH_EXE || path.join(root, 'target', 'debug', 'rmt-workbench.exe')
const pkg = path.join(root, 'dist', 'packages', 'test.conformance.rmtpkg')
for (const file of [exe, pkg]) {
  if (!existsSync(file)) throw new Error(`Missing ${file}. Build Workbench and run npm run build:conformance first.`)
}

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

async function getTargets(port) {
  try {
    return await (await fetch(`http://127.0.0.1:${port}/json`)).json()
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
  throw new Error(`Timed out waiting for WebView2 target on ${port}`)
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
      } catch {}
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

async function ensureExtensionsView(app) {
  const open = await app.main.eval(`!!document.querySelector('button[data-command="extensions"]')`)
  if (!open) throw new Error('extensions command missing')
  await app.main.eval(`document.querySelector('button[data-command="extensions"]')?.click(); true`)
  await sleep(300)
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
  throw new Error(`could not open install picker for ${id}`)
}

async function packageAction(app, id, label) {
  await app.main.wait(`(() => {
    const row = document.querySelector('[data-package="${id}"]');
    if (!row) return false;
    const button = [...row.querySelectorAll('button')].find(item => item.innerText.trim() === ${JSON.stringify(label)});
    return !!button && !button.disabled;
  })()`, { label: `${id} ${label} button enabled` })
  await app.main.eval(`(() => {
    const row = document.querySelector('[data-package="${id}"]');
    const button = [...row.querySelectorAll('button')].find(item => item.innerText.trim() === ${JSON.stringify(label)});
    if (button) button.click();
    return true;
  })()`)
  await sleep(350)
}

async function enable(app, id) {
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
    const checked = await app.main.eval(`(() => {
      const box = document.querySelector('dialog[open] input[type=checkbox]');
      if (!box) return false;
      if (!box.checked) box.click();
      return box.checked;
    })()`)
    assert.equal(checked, true, 'storage permission checkbox')
    await app.main.eval(`(() => {
      const button = [...document.querySelectorAll('dialog[open] button')].find(item => item.innerText.trim() === '确定');
      if (button) button.click();
      return true;
    })()`)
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
  throw new Error(`could not enable ${id}`)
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

async function connectFixturePage(app, timeout = 15000) {
  const target = await waitTarget(app.port, item => item.type === 'iframe' && item.url.includes('rmtui.localhost'), timeout)
  const frame = await Cdp.open(target.webSocketDebuggerUrl)
  await frame.wait(`!!document.querySelector('[data-role="draft"]')`, { timeout: 15000, label: 'fixture UI' })
  return frame
}

async function openFixturePage(app) {
  await runPalette(app, '一致性测试', '一致性测试')
  return connectFixturePage(app)
}

async function serverValue(frame) {
  return frame.eval(`document.querySelector('[data-role="server"]').textContent`)
}
async function draftValue(frame) {
  return frame.eval(`document.querySelector('[data-role="draft"]').value`)
}

async function closeAndChoose(app, choice) {
  await runPalette(app, '关闭', '关闭')
  await app.main.wait(`!!document.querySelector('dialog[open]') && document.querySelector('dialog[open]').innerText.includes('未保存')`, { timeout: 5000, label: 'dirty close dialog' })
  const chosen = await app.main.eval(`(() => {
    const target = [...document.querySelectorAll('dialog[open] button')].find(item => item.innerText.trim() === ${JSON.stringify(choice)});
    if (!target) return false;
    target.click();
    return true;
  })()`)
  assert.equal(chosen, true, `dialog choice ${choice}`)
  await sleep(600)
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

const home = await mkdtemp(path.join(os.tmpdir(), 'rmt-conformance-e2e-'))
let app
let second
let frame
try {
  app = await launch({ home, port: 9351, reset: true })
  await ensureExtensionsView(app)
  await installPackage(app, pkg, 'test.conformance')
  await enable(app, 'test.conformance')

  // Hidden commands are not listed in the palette.
  await openPalette(app, '设置一致性值')
  const hiddenVisible = await app.main.eval(`[...document.querySelectorAll('dialog[open] button')].some(item => (item.querySelector('.caption')?.textContent ?? item.innerText).includes('设置一致性值'))`)
  assert.equal(hiddenVisible, false, 'hidden fixture command must not appear in the palette')
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 })
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'palette closed' })

  frame = await openFixturePage(app)
  assert.equal(await draftValue(frame), '')
  assert.equal(await serverValue(frame), '')
  await setValue(frame, '[data-role="draft"]', 'draft-one')

  // Cancel must keep the page, draft and dirty state.
  await closeAndChoose(app, '取消')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'cancel closed dialog' })
  assert.equal(await draftValue(frame), 'draft-one')
  assert.ok((await getTargets(app.port)).some(item => item.type === 'iframe'))

  // Discard closes without persisting; reopening gets the backend's old value.
  await closeAndChoose(app, '放弃更改')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'discard closed dialog' })
  frame.close()
  await waitNoIframe(app)
  frame = await openFixturePage(app)
  assert.equal(await serverValue(frame), '')
  assert.notEqual(await draftValue(frame), 'draft-one')

  // Save on close persists via backend surface.save before the page closes.
  await setValue(frame, '[data-role="draft"]', 'saved-via-close')
  await sleep(150)
  await closeAndChoose(app, '保存')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'save closed dialog' })
  frame.close()
  await waitNoIframe(app)
  frame = await openFixturePage(app)
  assert.equal(await serverValue(frame), 'saved-via-close')
  assert.equal(await draftValue(frame), 'saved-via-close')

  // Failed close-save must keep the page and draft open.
  await setValue(frame, '[data-role="draft"]', '__FAIL_SAVE__')
  await sleep(150)
  await closeAndChoose(app, '保存')
  await app.main.wait(`!document.querySelector('dialog[open]')`, { label: 'failed save closed dialog' })
  assert.ok((await getTargets(app.port)).some(item => item.type === 'iframe'), 'failed save must keep the page open')
  assert.equal(await draftValue(frame), '__FAIL_SAVE__')

  // Two windows: broadcast reaches both mounted pages, but neither local draft is overwritten.
  second = await launch({ home, port: 9352, reset: false, args: ['--new-window'] })
  const frame2 = await openFixturePage(second)
  assert.equal(await serverValue(frame2), 'saved-via-close')
  const result = await frame2.eval(`window.workbench.then(api => api.command('test.conformance.set', { value: 'from-window-B' }))`)
  assert.equal(result?.ok, true)
  assert.equal(result?.value, 'from-window-B')
  for (const page of [frame, frame2]) {
    await page.wait(`document.querySelector('[data-role="server"]').textContent === 'from-window-B'`, { timeout: 8000, label: 'broadcast reached both windows' })
  }
  assert.equal(await draftValue(frame), '__FAIL_SAVE__', 'window A draft must not be overwritten by broadcast')
  assert.equal(await draftValue(frame2), 'saved-via-close', 'window B draft must not be overwritten by broadcast')
  frame2.close()
  await second.close(true)
  second = undefined
  console.log('PASS conformance: hidden command, dirty close cancel/discard/save, failed save kept open, cross-window broadcast')
} catch (error) {
  console.error('CONFORMANCE E2E FAILED:', error)
  if (app) {
    try {
      console.error('dialogs:', await app.main.eval(`document.querySelector('dialog[open]')?.innerText ?? null`))
      console.error('body tail:', await app.main.eval(`document.body.innerText.slice(-900)`))
    } catch {}
  }
  process.exitCode = 1
} finally {
  try { frame?.close() } catch {}
  try { await second?.close(false) } catch {}
  try { await app?.close(false) } catch {}
  await rm(home, { recursive: true, force: true }).catch(() => {})
}
