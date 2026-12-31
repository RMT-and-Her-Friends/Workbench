// Drive the actual shell on the isolated test desktop. Approval decisions
// stay in the per-scenario native fixture, outside the WebView.
import assert from 'node:assert/strict'

export function workspaceManagement(app){
  const page=app.main
  const ui=expr=>page.eval(expr)
  const wait=expr=>page.wait(expr,{timeout:7000})
  const role=name=>'document.querySelector(\'[data-role='+name+']\')'
  const click=async name=>{
    const target=role(name)
    await wait(target+'?.getClientRects().length&&!'+target+'.disabled')
    await ui(target+'.click();true')
  }
  const toggle=async(name,enabled,expectedImpact)=>{
    const root='document.querySelector(".update-row[data-plugin='+name+']")'
    const action=enabled?'enable':'disable'
    const btn=id=>root+'?.querySelector("[data-role=updates-'+id+']")'
    await ui("document.querySelector('.workspace-tabs button')?.click();true")
    await click('updates')
    await wait(btn(action)+'?.getClientRects().length&&!'+btn(action)+'.disabled')
    await ui(btn(action)+'.click();true')
    if(!enabled&&expectedImpact){
      await wait(role('updates-impact')+'?.getClientRects().length')
      assert.ok((await ui(role('updates-impact')+'.textContent')).includes(expectedImpact))
    }
    if(enabled||expectedImpact)await click('updates-confirm')
    await wait(btn(enabled?'disable':'enable')+'?.getClientRects().length')
    await click('updates-close')
  }
  async function transfer(name,source,deny=false,privateText='第三方草稿'){
    const row='document.querySelector(".update-row[data-plugin='+name+']")'
    const enabled=row+'?.querySelector("[data-role=updates-enable]")'
    await ui("document.querySelector('.workspace-tabs button')?.click();true")
    await click('updates')
    const button=row+'?.querySelector("[data-role=updates-retained]")'
    await wait(button+'?.getClientRects().length')
    await ui(button+'.click();true')
    const choice=`document.querySelector('[data-origin="${source}"] [data-role=updates-transfer]')`
    await wait(choice+'?.getClientRects().length')
    const reviews=()=>app.reviews.filter(r=>r.kind==='storage')
    const before=reviews().length
    if(deny)app.denyNextReview('storage')
    await ui(choice+'.click();true')
    await wait(enabled+'?.getClientRects().length')
    if(app.denyNextReview){
      assert.equal(reviews().length,before+1)
      assert.ok(reviews().at(-1).text.includes('目标插件　'+name))
      assert.ok(!reviews().at(-1).text.includes(privateText))
    }
    await click('updates-close')
  }
  async function reviewPending(){
    await click('updates')
    await click('updates-review-pending')
    await wait('!'+role('updates-review-pending')+'&&!!'+role('updates-disable'))
    await click('updates-close')
  }
  return {toggle,transfer,reviewPending}
}
