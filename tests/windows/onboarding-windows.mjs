// Clean profile. Run only a calculation, without a model or real input.
import assert from 'node:assert/strict'
import {existsSync} from 'node:fs'
import {mkdtemp,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue} from '../helpers/windows.mjs'

const home = await mkdtemp(path.join(os.tmpdir(),'rmt-onboarding-'))
const port = 9493
let app,page
const ui = expression => page.eval(expression)
const wait = expression => page.wait(expression)
const role = name => '[data-role="'+name+'"]'
const el = selector => 'document.querySelector('+JSON.stringify(selector)+')'
async function click(name,selector=role(name)) {
  const button = `[...document.querySelectorAll(${JSON.stringify(selector)})].find(e=>e.getClientRects().length&&!e.disabled&&!e.closest('[inert]'))`
  await page.wait('!!'+button,{label:name})
  await ui(button+'.click(); true')
}
async function openHome() {
  if (app) assert.equal((await app.close()).code,0)
  app = null
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  app = await launch({home,port})
  page = await app.main.workspace('rmt-macro')
  await wait(el(role('home-macro-new'))+'?.disabled===false')
}

try {
  await openHome()
  assert.match(await ui(el('.home-automation')+'.innerText'),/本地自动化/)
  assert.equal(await ui(el(role('home-launcher'))+'.hidden'),true)
  assert.equal(await ui('!!document.querySelector("dialog[open]")'),false)
  await click('home-example')
  await wait(el('.mc-title')+'.textContent.includes("示例")')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="success" && '+el('.mc-log')+'.textContent.includes("851")')
  await openHome()
  await wait(el(role('home-example'))+'.hidden')
  assert.equal(existsSync(path.join(home,'ai','settings.json')),false)
  console.log('PASS opt-in example creates a local macro, runs to 851, hides after first use')
  await click('home-macro-new')
  await click('macro-add')
  await click('calculation','[data-macro-tool="calculate"]')
  const field = 'input[data-param="expression"],textarea[data-param="expression"]'
  await wait(el(field)+'?.getClientRects().length')
  await setValue(page,field,'23 * 37')
  await ui(el(field)+'.blur();true')
  await click('macro-run')
  await wait(el(role('macro-status'))+'.dataset.state==="success" && '+el('.mc-log')+'.textContent.includes("851")')
  await openHome()
  await click('home-launcher')
  await click('launcher-close')
  assert.equal(existsSync(path.join(home,'ai','settings.json')),false)
  console.log('PASS home → new macro → calculation 851 → quick launcher, with no model configured')

  assert.equal((await app.close()).code,0)
  app = null
} finally {
  if (app) await app.close()
  await rm(home,{recursive:true,force:true,maxRetries:8,retryDelay:250})
}
