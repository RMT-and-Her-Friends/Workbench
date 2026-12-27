import {chromium} from 'playwright-core'
import {browserError, launchRuntime, RuntimeError} from './runtime.mjs'
import {openView} from './view.mjs'
import {randomUUID} from 'node:crypto'
import {mkdtempSync} from 'node:fs'
import {rm} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join, resolve} from 'node:path'

export function webUrl(value) {
  let url
  try { url = new URL(value) } catch {}
  if (!url || !/^https?:\/\//i.test(value) || url.username || url.password || /[\\\s]/.test(value))
    throw new RuntimeError('url_invalid')
  return url.href
}

// Fixed page-side operation. Selectors and coordinates are data, never JavaScript.
function inspect(nodes, {pick, x, y, limit}) {
  const fields = 'input,textarea,select,[contenteditable],[role="textbox"]'
  function inField(el) {
    // CSS locators can cross shadow roots. Check their hosts as well.
    while (el) {
      if (el.isContentEditable || el.closest(fields)) return true
      const root = el.getRootNode()
      el = root.nodeType === Node.DOCUMENT_FRAGMENT_NODE ? root.host : null
    }
    return false
  }
  function pageText(el) {
    // Use native rendered text on intact branches. A detached clone loses
    // layout and exposes hidden text, and changing the live DOM disturbs editors.
    const rendered = node => node.innerText ?? node.textContent ?? ''
    if (!el.querySelector(fields)) return rendered(el)
    let text = ''
    function line() {
      if (text.endsWith(' ')) text = text.slice(0, -1)
      if (text && !text.endsWith('\n')) text += '\n'
    }
    function visit(node) {
      if (node.matches(fields) || node.isContentEditable) return
      const style = getComputedStyle(node)
      if (style.display === 'none' || style.contentVisibility === 'hidden') return
      if (node.localName === 'br') {
        if (style.visibility === 'visible') text += '\n'
        return
      }
      const block = !style.display.startsWith('inline') && style.display !== 'contents'
      if (block) line()
      if (node !== el && !node.querySelector(fields)) text += rendered(node)
      else for (const child of node.childNodes) {
        if (text.length >= 512) break
        if (child.nodeType === Node.ELEMENT_NODE) visit(child)
        else if (child.nodeType === Node.TEXT_NODE && style.visibility === 'visible') {
          if (style.whiteSpace.startsWith('pre')) text += child.data
          else {
            const value = child.data.replace(/[ \t\r\n\f]+/g, ' ')
            text += text.endsWith(' ') || text.endsWith('\n') ? value.trimStart() : value
          }
        }
        text = text.trimStart()
      }
      if (block) line()
    }
    visit(el)
    return text
  }
  function selector(node) {
    const path = []
    for (let el = node; el; el = el.parentElement) {
      if (el.id) {
        const id = '#' + CSS.escape(el.id)
        if (!id.includes('>>') && document.querySelectorAll(id).length === 1) {
          path.unshift(id)
          break
        }
      }
      let index = 1
      for (let prev = el.previousElementSibling; prev; prev = prev.previousElementSibling) index++
      path.unshift(':nth-child(' + index + ')')
    }
    const css = path.join(' > ')
    return css.length <= 1024 && document.querySelector(css) === node ? css : null
  }
  function describe(el) {
    const rect = el.getBoundingClientRect()
    const tag = el.localName
    const sensitive = inField(el)
    const text = sensitive ? '' : pageText(el).trim().slice(0, 512)
    const info = {
      tag, text, visible:!!(rect.width && rect.height && getComputedStyle(el).visibility === 'visible'),
      x:Math.round(rect.x), y:Math.round(rect.y), width:Math.round(rect.width), height:Math.round(rect.height)
    }
    if (!sensitive && tag === 'a' && /^https?:$/.test(el.protocol) && !el.username && !el.password)
      info.href = el.href.slice(0, 1024)
    if (pick) info.selector = selector(el)
    return info
  }
  if (pick && x !== undefined) {
    const hit = document.elementFromPoint(x, y)
    if (!hit) return {found:false}
    return {found:true, ...describe(hit)}
  }
  if (pick) nodes = nodes.filter(el => {
    const r = el.getBoundingClientRect()
    return r.width && r.height && r.right > 0 && r.bottom > 0 && r.left < innerWidth &&
      r.top < innerHeight && getComputedStyle(el).visibility === 'visible'
  })
  const count = nodes.length
  if (limit === undefined)
    return {found:!!count, count, ...(count === 1 ? {element:describe(nodes[0])} : {})}
  return {count, truncated:count > limit, items:nodes.slice(0, limit).map(describe)}
}

const maxTabs = 12
const tempRoot = resolve(process.env.PLUGIN_INSTANCE_DATA || tmpdir())
const viewport = {width:1280, height:720}
const interactive = 'a[href],button,input:not([type=hidden]),textarea,select,[role=button],[contenteditable=true]'

export class BrowserSession {
  #prefix = randomUUID().slice(0, 12)
  #next = 0
  #state
  #closing
  constructor(records) { this.records=records }

  page(id) {
    const session=this.#state
    return session?.tabs.get(id ?? session.current)
  }

  async preview() {
    const page=this.page()
    if(!page || page.isClosed()) throw new RuntimeError('tab_missing')
    const url=webUrl(page.url())
    const image=await page.screenshot({type:'png',scale:'css',timeout:2000})
    if(this.page()!==page || page.isClosed() || page.url()!==url || image.length>4*1024*1024) throw new RuntimeError('page_failed')
    return image.toString('base64')
  }

  close() {
    const state = this.#state
    if (!state) return this.#closing
    this.#state = undefined
    // Also handle cancellation between spawning the browser and completing its handshake.
    this.#closing = Promise.allSettled([state.view?.close(), state.launch.then(browser => browser.close())])
      .then(() => rm(state.dir, {recursive:true, force:true, maxRetries:5}))
      .catch(() => { process.exitCode = 1 })
    return this.#closing
  }

  async #start(engine,mode) {
    // Playwright uses os.tmpdir() for its profile. Chromium can leave sibling logs
    // there too. Remove only the unique directory created by this process.
    let dir
    try { dir = mkdtempSync(join(tempRoot, 'rmt-browser-')) }
    catch { throw new RuntimeError('launch_failed') }
    for (const key of ['TMP', 'TEMP', 'TMPDIR']) process.env[key] = dir
    const state = this.#state = {
      dir, engine, mode, tabs:new Map(),
      launch:launchRuntime(chromium, {
        headless:mode==='headless', chromiumSandbox:true, timeout:10000,
        handleSIGINT:false, handleSIGTERM:false, handleSIGHUP:false,
        args:['--disable-sync', '--disable-extensions', '--no-first-run', '--auth-server-allowlist=']
      },engine)
    }
    try {
      const browser = await state.launch
      if (state !== this.#state) throw new Error()
      browser.once('disconnected', () => {
        if (this.#state !== state) return
        this.records?.disconnected()
        void this.close()
      })
      const context = state.context = await browser.newContext({
        viewport, acceptDownloads:false, serviceWorkers:'block', permissions:[]
      })
      context.setDefaultTimeout(5000)
      await this.records?.observeContext(context, engine)
      await context.route('**/*', route => {
        try { webUrl(route.request().url()) } catch { return route.abort('blockedbyclient') }
        return route.continue()
      })
      context.on('page', page => {
        if (state.tabs.size >= maxTabs) return void page.close().catch(() => {})
        const id = this.#prefix + '-' + (++this.#next)
        state.tabs.set(id, page)
        this.records?.watch(page, engine)
        page.on('close', () => {
          state.tabs.delete(id)
          if (state.current === id) state.current = undefined
        })
        page.on('framenavigated', frame => {
          if (frame !== page.mainFrame() || frame.url() === 'about:blank') return
          try { webUrl(frame.url()) } catch { void page.close().catch(() => {}) }
        })
      })
      if(engine==='moli' && mode==='headed') {
        state.view=await openView(state,()=>{
          if (this.#state === state) {
            this.records?.disconnected()
            void this.close()
          }
        }, () => this.records?.interactionFailed())
        if(this.#state!==state){
          await state.view.close()
          throw new RuntimeError('view_missing')
        }
      }
      return state
    } catch (error) {
      await this.close()
      throw browserError(error, 'launch')
    }
  }

  async #info(tab_id, page) {
    const url = page.url()
    if (url === 'about:blank') return {tab_id, url, title:''}
    return {tab_id, url:webUrl(url).slice(0, 4096), title:(await page.title()).slice(0, 256)}
  }

  async execute(name, args) {
    try { return await this.#execute(name, args) }
    catch (error) { throw browserError(error, name, args) }
  }

  async #execute(name, args) {
    const state = this.#state
    if (name === 'browser_tabs') {
      const tabs = []
      for (const [id, page] of state?.tabs ?? []) tabs.push(await this.#info(id, page))
      return {current:state?.current ?? null, tabs}
    }
    if (name === 'browser_open') {
      const engine=args.engine ?? state?.engine ?? process.env.BROWSER_ENGINE ?? 'auto'
      const mode=args.mode ?? state?.mode ?? process.env.BROWSER_MODE ?? 'headless'
      if(!['headless','headed'].includes(mode)) throw new RuntimeError('browser_config')
      if(state && (engine!==state.engine || mode!==state.mode)){
        if(state.tabs.size || args.tab_id) throw new RuntimeError('session_config')
        await this.close()
      }
      if(args.tab_id){
        const target=this.page(args.tab_id)
        if(!target) throw new RuntimeError('tab_missing')
        return this.#navigate(state,args.tab_id,target,args.url)
      }
      const session = this.#state ?? await this.#start(engine,mode)
      if (session.tabs.size >= maxTabs) throw new RuntimeError('tab_limit')
      let page, timer
      try {
        // CDP can leave newPage pending if Windows failed to start a renderer.
        page = await Promise.race([session.context.newPage(), new Promise((_, reject) => {
          timer = setTimeout(() => reject(new RuntimeError('tab_timeout', true)), 10000)
        })])
      } catch (error) {
        await this.close()
        throw browserError(error, 'tab')
      } finally {
        clearTimeout(timer)
      }
      const id = [...session.tabs].find(([, p]) => p === page)?.[0]
      try {
        if (!id) throw new RuntimeError('tab_failed')
        return await this.#navigate(session, id, page, args.url)
      } catch (error) {
        await page.close().catch(() => {})
        throw error
      }
    }
    const tab_id = args.tab_id ?? state?.current
    const page = state?.tabs.get(tab_id)
    if (!page) throw new RuntimeError('tab_missing')
    if (name === 'browser_close') {
      await page.close()
      return {tab_id, closed:true}
    }
    webUrl(page.url())
    if (name === 'browser_switch') {
      await page.bringToFront()
      state.current = tab_id
      return this.#info(tab_id, page)
    }
    if (name === 'browser_pick') {
      const {x,y} = args
      return {tab_id, ...await page.locator(interactive).evaluateAll(inspect, {pick:true, x, y, limit:32})}
    }
    // Force the requested selector engine. Never pass arbitrary Playwright selector chains.
    const element = page.locator((args.by ?? 'css') + '=' + args.selector)
    if (name === 'browser_find' || name === 'browser_extract') {
      const limit = name === 'browser_extract' ? args.limit ?? 20 : undefined
      return {tab_id, ...await element.evaluateAll(inspect, {limit})}
    }
    if (name === 'browser_wait') {
      const target = args.text ? element.filter({hasText:args.text}) : element
      const state = args.state ?? 'visible'
      await target.waitFor({state, timeout:args.timeout_ms ?? 5000})
      return {tab_id, matched:true, state}
    }
    // Keep the checked element handle. Re-resolving after a DOM replacement could
    // put user input into a different field from the one we just inspected.
    const handle = await element.elementHandle()
    try {
      const blocked = await handle.evaluate((el, filling) => {
        // A label can otherwise retarget Playwright's fill/click to its control.
        const restricted = 'input[type=file],input[type=password]'
        if (el.matches(restricted) || el.closest('label')?.control?.matches(restricted)) return 'input_restricted'
        if (filling && !el.matches('input,textarea') && !el.isContentEditable) return 'not_editable'
        const link = el.closest('a[href],area[href]')
        if (link && (!/^https?:$/.test(link.protocol) || link.username || link.password || link.hasAttribute('download')))
          return 'link_restricted'
      }, name === 'browser_fill')
      if (blocked) throw new RuntimeError(blocked)
      if (name === 'browser_fill') await handle.fill(args.text)
      else if (name === 'browser_click') {
        if (args.action === 'double') await handle.dblclick()
        else await handle.click({button:args.action === 'right' ? 'right' : 'left'})
      } else throw new RuntimeError('arguments_invalid')
      return {tab_id, done:true}
    } catch (error) {
      throw browserError(error, 'action')
    } finally {
      await handle.dispose().catch(() => {})
    }
  }

  async #navigate(state, id, page, url) {
    const response = await page.goto(webUrl(url), {waitUntil:'domcontentloaded', timeout:12000})
    const info = await this.#info(id, page)
    state.current = id
    return {...info, status:response?.status() ?? null, engine:state.engine, mode:state.mode}
  }
}
