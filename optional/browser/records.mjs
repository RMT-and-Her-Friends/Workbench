import {randomUUID} from 'node:crypto'
import {lstatSync, mkdirSync, opendirSync, readFileSync, realpathSync, rmdirSync, unlinkSync, writeFileSync} from 'node:fs'
import {isAbsolute, join, parse, resolve} from 'node:path'

const hints = JSON.parse(readFileSync(new URL('./plugin.json', import.meta.url))).extensions['local.rmt.workbench'].errorHints
const scriptSignal = 'rmt-browser:script-error'
const actions = {
  browser_open:'打开网页', browser_tabs:'列出网页标签', browser_switch:'切换网页标签',
  browser_close:'关闭网页标签', browser_pick:'拾取网页元素', browser_find:'查找网页元素',
  browser_click:'点击网页元素', browser_fill:'填写网页输入框', browser_wait:'等待网页元素',
  browser_extract:'提取网页元素'
}
function lookup(table, key, fallback) {
  return typeof key === 'string' && Object.hasOwn(table, key) ? table[key] : fallback
}

const png = Buffer.from('89504e470d0a1a0a', 'hex')
const shotName = /^rmt-browser-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.png$/
function directory(path) {
  return lstatSync(path).isDirectory() && realpathSync.native(path) === path
}
function shotDirectory(root) {
  if (!root || !isAbsolute(root) || root !== resolve(root) || root === parse(root).root ||
      (process.platform === 'win32' && !/^[a-z]:\\/i.test(root)) || !directory(root)) return
  const dir = join(root, 'browser-errors')
  try { mkdirSync(dir, {mode:0o700}) } catch (error) { if (error.code !== 'EEXIST') throw error }
  if (directory(dir)) return dir
}

// PLUGIN_DATA is shared by isolated instances. Skip a contended write instead of
// racing cleanup or following a link. Never overwrite an existing file.
function storeShot(dir, bytes) {
  const lock = join(dir, '.writing')
  try { mkdirSync(lock, {mode:0o700}) } catch (error) {
    // A force-stopped instance may leave an empty lock behind. Normal writes
    // are synchronous, bounded and never hold the lock while taking a shot.
    if (error.code !== 'EEXIST' || !directory(lock) || Date.now() - lstatSync(lock).mtimeMs < 300000)
      return false
    rmdirSync(lock)
    mkdirSync(lock, {mode:0o700})
  }
  try {
    const files = []
    const entries = opendirSync(dir)
    try {
      for (let i = 0; ; i++) {
        const entry = entries.readSync()
        if (!entry) break
        if (i >= 128) return false
        if (!entry.isFile() || !shotName.test(entry.name)) continue
        const path = join(dir, entry.name)
        const stat = lstatSync(path)
        if (stat.isFile() && stat.nlink === 1) files.push({path, time:stat.mtimeMs})
      }
    } finally { entries.closeSync() }
    files.sort((a, b) => b.time - a.time)
    for (const file of files.slice(9)) unlinkSync(file.path)
    writeFileSync(join(dir, 'rmt-browser-' + randomUUID() + '.png'), bytes, {flag:'wx', mode:0o600})
    return true
  } finally { rmdirSync(lock) }
}

function suitable(page) {
  if (!page || page.isClosed()) return false
  const url = new URL(page.url())
  const size = page.viewportSize()
  return /^(https?):$/.test(url.protocol) && !url.username && !url.password &&
    size?.width > 0 && size.width <= 1920 && size.height > 0 && size.height <= 1080
}

const fields = 'input, textarea, select, [contenteditable], [role="textbox"], iframe, frame'
async function capture(root, page, engine) {
  if (!suitable(page)) return false
  const dir = shotDirectory(root)
  if (!dir) return false
  const url = page.url()
  let timer
  try {
    const bytes = await Promise.race([
      page.screenshot({
        type:'png', fullPage:false, scale:'css', timeout:1200,
        // Moli 1.1.37 cannot create Playwright's overlay masks. Its screenshot
        // stylesheet hides fields without reflow and is removed after capture.
        ...(engine === 'moli'
          ? {style:fields + ' {visibility:hidden!important;opacity:0!important}'}
          : {mask:[page.locator(fields)], maskColor:'#222222'})
      }),
      new Promise(resolve => { timer = setTimeout(resolve, 1500) })
    ])
    return Buffer.isBuffer(bytes) && bytes.length <= 4 * 1024 * 1024 && bytes.subarray(0, 8).equals(png) &&
      suitable(page) && page.url() === url && shotDirectory(root) === dir && storeShot(dir, bytes)
  } finally { clearTimeout(timer) }
}

export class BrowserRecords {
  #notify
  #active
  #pages = new Map()
  #recent = new Map()
  #shots = process.env.BROWSER_ERROR_SHOTS === '1' && process.env.PLUGIN_DATA

  constructor(notify) { this.#notify = notify }

  start(name) {
    this.#active = {action:lookup(actions, name, '浏览器操作'), time:performance.now()}
  }

  finish() { this.#active = undefined }

  #send(level, message, active = this.#active) {
    const data = {message}
    if (active) {
      data.message = active.action + '｜' + message
      data.elapsedMs = Math.max(0, Math.round(performance.now() - active.time))
    }
    try { this.#notify({level, logger:'browser', data}) } catch {}
  }

  // Bound noise across tabs, including pages that repeatedly open dialogs.
  // Tool failures bypass this limit even if the same action fails again.
  #event(key, message, level = 'warning') {
    const now = performance.now()
    if (now - this.#recent.get(key) < 3000) return
    this.#recent.set(key, now)
    this.#send(level, message)
  }

  disconnected() {
    this.#event('disconnect', '浏览器连接已中断，会话已关闭。请检查当前任务。', 'warning')
  }

  interactionFailed() {
    this.#event('interaction', '窗口操作未完成，请检查当前页面。', 'error')
  }

  async observeContext(context, engine) {
    if (engine !== 'moli') return
    // Some Moli callbacks raise a DOM ErrorEvent without a CDP exception.
    // Forward a constant marker, never the exception, stack or rejected value.
    await context.addInitScript(marker => {
      const warn = console.warn.bind(console, marker)
      window.addEventListener('error', event => {
        if (event instanceof ErrorEvent) warn()
      }, true)
      window.addEventListener('unhandledrejection', () => warn(), true)
    }, scriptSignal)
  }

  watch(page, engine) {
    if (this.#pages.has(page)) return
    let navigated = page.url() !== 'about:blank'
    const handlers = {
      framenavigated:frame => {
        if (frame !== page.mainFrame()) return
        if (navigated && frame.url() !== 'about:blank')
          this.#event('navigation', '当前标签页发生跳转，请核对页面是否符合预期。', 'info')
        navigated = true
      },
      response:response => {
        try {
          const request = response.request()
          if (!request.isNavigationRequest() || request.frame() !== page.mainFrame()) return
          const status = response.status()
          if (Number.isInteger(status) && status >= 400 && status <= 599)
            this.#event('http', '网页主文档返回 HTTP ' + status + '，请检查页面是否可用。')
          else if ([301, 302, 303, 307, 308].includes(status))
            this.#event('redirect', '网页发生重定向（HTTP ' + status + '），请核对最终页面。', 'info')
        } catch {} // A navigation can lose its frame during teardown.
      },
      dialog:async dialog => {
        // Installing a listener disables Playwright's automatic dialog handling.
        // Match its default, including allowing beforeunload navigation.
        try {
          const leaving = dialog.type() === 'beforeunload'
          if (leaving) await dialog.accept()
          else await dialog.dismiss()
          if (leaving) this.#event('leave', '网页请求确认离开，已自动允许离开。')
          else this.#event('dialog', '网页弹出对话框，已自动关闭，未提交输入或确认操作。')
        } catch { this.#event('dialogFailed', '未能自动处理网页对话框，请检查页面状态。') }
      },
      crash:() => this.#event('crash', '网页进程崩溃，请重新打开网页。', 'error'),
      popup:() => this.#event('popup', '网页打开了新窗口，请列出标签页并确认操作目标。'),
      pageerror:() => this.#event('script', '网页脚本发生未捕获异常，部分功能可能不可用。'),
      close:() => {
        for (const [event, fn] of Object.entries(handlers)) page.off(event, fn)
        this.#pages.delete(page)
      }
    }
    if (engine === 'moli') handlers.console = entry => {
      if (entry.type() === 'warning' && entry.text() === scriptSignal) handlers.pageerror()
    }
    this.#pages.set(page, {handlers, engine})
    for (const [event, fn] of Object.entries(handlers)) page.on(event, fn)
  }

  async failure(error, page, busyName) {
    // Rebuild the reason from the local manifest even if error.message is forged.
    const active = arguments.length > 2
      ? {action:lookup(actions, busyName, '浏览器操作'), time:performance.now()} : this.#active
    const reason = lookup(hints, error?.key, hints.page_failed)
    this.#send('error', '失败。' + reason, active)
    if (!this.#shots || !page) return
    let saved = false
    try { saved = await capture(this.#shots, page, this.#pages.get(page)?.engine) } catch {}
    if (saved) this.#send('info', '已在插件数据目录 browser-errors 中保存失败截图。', active)
    else this.#send('warning', '未保存失败截图，请检查页面状态和插件数据目录。', active)
  }

  close() {
    for (const {handlers} of this.#pages.values()) handlers.close()
    this.#recent.clear()
    this.finish()
  }
}
