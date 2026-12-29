import {stripVTControlCharacters} from 'node:util'
import {existsSync, readFileSync} from 'node:fs'
import {isAbsolute, join} from 'node:path'
import {launchMoli} from './moli.mjs'

const hints = JSON.parse(readFileSync(new URL('./plugin.json', import.meta.url))).extensions['local.rmt.workbench'].errorHints

// Only a registered static hint may cross the MCP boundary.
export class RuntimeError extends Error {
  constructor(key, timeout = false) {
    if (!Object.hasOwn(hints, key)) key = 'page_failed'
    super(hints[key])
    this.key = key
    this.timeout = timeout
  }
}

// Match only known Playwright diagnostics. Never copy browser or page data into hints.
export function browserError(error, stage, args = {}) {
  if (error instanceof RuntimeError) return error
  const timeout = error?.name === 'TimeoutError'
  const message = error?.message ?? ''
  if (stage === 'launch' || stage === 'tab')
    return new RuntimeError(stage + (timeout ? '_timeout' : '_failed'), timeout)
  if (stage === 'action') {
    // Earlier retries may have waited on visibility before an actual click.
    const log = stripVTControlCharacters(message)
    if (timeout && !/performing .* action|action done|waiting for scheduled navigations/.test(log)) {
      const state = log.match(/^ +- element is not (visible|enabled|editable)$/gm)?.at(-1)
      if (state) return new RuntimeError(state.endsWith('visible') ? 'element_hidden' : 'element_disabled', true)
    }
    return new RuntimeError(timeout ? 'action_timeout' : 'action_failed', timeout)
  }
  if (stage === 'browser_open') {
    if (timeout) return new RuntimeError('navigation_timeout', true)
    if (/^page\.goto: net::ERR_CERT_/.test(message)) return new RuntimeError('certificate_failed')
    if (/^page\.goto: net::ERR_(CONNECTION|NAME|NETWORK|TIMED_OUT|INTERNET|PROXY|TUNNEL|ADDRESS|DNS)/.test(message))
      return new RuntimeError('network_failed')
    return new RuntimeError('navigation_failed')
  }
  if (timeout) {
    if (stage === 'browser_wait') return new RuntimeError(args.text ? 'wait_text_timeout' : 'wait_state_timeout', true)
    if (stage === 'browser_click' || stage === 'browser_fill') return new RuntimeError('element_missing', true)
    return new RuntimeError('page_timeout', true)
  }
  if (/Target page, context or browser has been closed/.test(message)) return new RuntimeError('tab_missing')
  if (args.selector) {
    // Moli reports a bare DOMException for malformed XPath queries.
    if (args.by === 'xpath' && /^locator\.\w+: DOMException(?:\n|$)/.test(message))
      return new RuntimeError('selector_invalid')
    if (/strict mode violation:/.test(message)) return new RuntimeError('element_multiple')
    if (/while parsing (?:css )?selector|not a valid (?:XPath expression|selector)|Failed to execute '(?:evaluate|querySelectorAll)'|Malformed selector|InvalidSelectorError|Unexpected token/i.test(message))
      return new RuntimeError('selector_invalid')
  }
  return new RuntimeError('page_failed')
}

function installedChromium() {
  if (process.platform !== 'win32') return
  for (const root of [process.env.ProgramFiles, process.env['ProgramFiles(x86)'], process.env.LOCALAPPDATA]) {
    if (!root || !isAbsolute(root)) continue
    const exe = join(root, 'Chromium', 'Application', 'chrome.exe')
    if (existsSync(exe)) return exe
  }
}

// A tool can select a named runtime, never a path, switch, profile or endpoint.
export async function launchRuntime(chromium, options, preference = process.env.BROWSER_ENGINE ?? 'auto', findChromium = installedChromium) {
  if (preference === 'moli') {
    try {
      return await launchMoli(chromium, options.timeout)
    } catch (error) {
      if (error.code === 'ENOENT' && error.syscall?.startsWith('spawn ')) throw new RuntimeError('moli_missing')
      throw browserError(error, 'launch')
    }
  }
  const supported = ['msedge', 'chrome', 'chromium']
  if (preference !== 'auto' && !supported.includes(preference))
    throw new RuntimeError('browser_config')
  for (const name of preference === 'auto' ? supported : [preference]) {
    if (name === 'chromium') {
      const executablePath = findChromium()
      if (executablePath) return chromium.launch({...options, executablePath})
    }
    // Playwright's full Chromium and headless shell are separate installations.
    const channels = name === 'chromium' && options.headless !== false ? ['chromium', undefined] : [name]
    for (const channel of channels) {
      try {
        return await chromium.launch({...options, channel})
      } catch (error) {
        // A sandbox failure, launch timeout or crash must not cause a retry
        // with a different browser or weaker process isolation.
        if (!/Chromium distribution '(?:msedge|chrome)' is not found|Executable doesn't exist at /.test(error.message))
          throw error
      }
    }
  }
  throw new RuntimeError('browser_missing')
}
