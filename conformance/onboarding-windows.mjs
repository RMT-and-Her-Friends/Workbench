// Clean profile. Run only a calculation, without a model or real input.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {chatTools} from './mcp-interop.mjs'
import {getTargets,launch,setValue} from './windows.mjs'

const home = await mkdtemp(path.join(os.tmpdir(),'rmt-onboarding-'))
const port = 9493
let app
const ui = expression => app.main.eval(expression)
const wait = expression => app.main.wait(expression)
const role = name => '[data-role="'+name+'"]'
const el = selector => 'document.querySelector('+JSON.stringify(selector)+')'
const toggle = el(role('tool-toggle'))
const checked = kind => ui(`[...document.querySelectorAll('input[data-${kind}]:checked')].map(t=>t.getAttribute('data-${kind}')).sort()`)
async function click(name,selector=role(name)) {
  const button = `[...document.querySelectorAll(${JSON.stringify(selector)})].find(e=>e.getClientRects().length&&!e.disabled&&!e.closest('[inert]'))`
  await app.main.wait('!!'+button,{label:name})
  await ui(button+'.click(); true')
}
async function selection(names) {
  assert.deepEqual(await checked('tool'),names)
  assert.deepEqual(await checked('side-tool'),names)
  assert.equal(await ui(toggle+'.ariaPressed'),String(names.length>0))
}

try {
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app = await launch({home,port})
  await wait(el(role('home-macro-new'))+'.disabled===false')
  assert.match(await ui(el('.home-automation')+'.innerText'),/无需配置模型/)
  assert.equal(await ui(el(role('home-launcher'))+'.hidden'),true)
  assert.equal(await ui('!!document.querySelector("dialog[open]")'),false)
  await click('home-example')
  await wait(el('.mc-title')+'.textContent.includes("示例")')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="success" && '+el('.mc-log')+'.textContent.includes("851")')
  await click('home',role('new-chat')+','+role('new-chat-compact'))
  await wait(el(role('home-example'))+'.hidden')
  assert.equal(existsSync(path.join(home,'ai','settings.json')),false)
  console.log('PASS opt-in example creates a local macro, runs to 851, hides after first use')
  await click('home-macro-new')
  await click('macro-add')
  await click('calculation','[data-macro-tool="calculate"]')
  const field = 'input[data-param="expression"],textarea[data-param="expression"]'
  await wait(el(field)+'?.getClientRects().length')
  await setValue(app.main,field,'23 * 37')
  await ui(el(field)+'.blur();true')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="success" && '+el('.mc-log')+'.textContent.includes("851")')
  await click('home',role('new-chat')+','+role('new-chat-compact'))
  await click('home-launcher')
  await click('launcher-close')
  assert.equal(existsSync(path.join(home,'ai','settings.json')),false)
  console.log('PASS home → new macro → calculation 851 → quick launcher, with no model configured')

  await click('tool-toggle')
  await wait('!!document.querySelector("#tool-menu:popover-open")')
  await selection([])
  await click('select basic group','[data-tool-group="basic"]')
  const basic = await checked('tool')
  assert.ok(basic.includes('calculate') && basic.includes('wait') && !basic.includes('read_file'))
  await selection(basic)
  await click('individual file tool','input[data-tool="read_file"]')
  await click('clear basic group','[data-tool-group="basic"]')
  await selection(['read_file'])
  await click('tool-done')
  await click('tool-toggle')
  assert.deepEqual(await checked('side-tool'),[])
  await click('tool-toggle')
  await click('tool-manage')
  await selection(['read_file'])
  await click('tool-select-all')
  await selection(chatTools)
  await click('tool-clear')
  await selection([])
  await click('tool-done')
  await click('tool-toggle')
  await wait('!!document.querySelector("#tool-menu:popover-open")')
  await selection([])
  await click('tool-done')
  console.log('PASS opt-in, groups, single tool, restore, explicit built-in selection and clear')
  assert.equal((await app.close()).code,0)
  app = null
} finally {
  if (app) await app.close()
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:250})
}
