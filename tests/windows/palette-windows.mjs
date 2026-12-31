// Exercise the action palette in an isolated WebView2 profile, without running macros.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,root,setValue,until} from '../helpers/windows.mjs'

const port=9414
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-palette-'))
const library=path.join(createMacroStore(home),'library.json')
const book=async()=>JSON.parse(await readFile(macroFile(home,'library.json'),'utf8'))
const macro=(id,name,parent=null)=>({kind:'macro',id,name,parent,steps:[],action:{enabled:true,inputs:[]}})
const items=[
  macro('caller','订单流程'),macro('root','检查库存'),
  {kind:'folder',id:'orders',name:'订单',parent:null},
  {kind:'folder',id:'archive',name:'归档',parent:'orders'},
  macro('first','读取数量','orders'),macro('second','读取数量','archive')
]
const el=s=>'document.querySelector('+JSON.stringify(s)+')'
const role=name=>'[data-role="macro-'+name+'"]'
const panel='#ms-actions '
const results=panel+'.ms-results '
const folder=id=>'details[data-action-folder="'+id+'"]'
const custom=id=>'.ms-action[data-custom-action="'+id+'"]'
const variable='.ms-action[data-macro-tool="variable"]'
const calculate='.ms-action[data-macro-tool="calculate"]'
const second=custom('second')
const cards='document.querySelectorAll(".mc-steps .mc-card").length'
let app
const ui=expr=>app.main.eval(expr)
const wait=expr=>app.main.wait(expr)
async function click(selector){
  const target=el(selector)
  await wait(target+'?.getClientRects().length && !'+target+'.disabled && !'+target+'.closest("[inert]")')
  await ui(target+'.click();true')
}
const filter=name=>click(panel+role('filter-'+name))
async function shot(name){
  if(process.env.RMT_ACTION_SHOTS!=='1')return
  const {result}=await app.main.send('Page.captureScreenshot',{format:'png'})
  await writeFile(path.join(root,'target',name+'.png'),Buffer.from(result.data,'base64'))
}
async function open(){
  app=await launch({home,port})
  await click('[data-macro-id="caller"]')
  await click(role('add'))
  await wait(el(results+calculate)+'?.getClientRects().length')
  assert.equal(await ui('!!'+el(results+custom('caller'))),false)
}
async function folders(){
  const parent=results+folder('orders')
  const child=parent+' '+folder('archive')
  await wait(el(child+' '+second)+'?.getClientRects().length')
  assert.equal(await ui(el(results+custom('first'))+'.closest("[data-action-folder]").dataset.actionFolder'),'orders')
  assert.equal(await ui('!!'+el(results+custom('root'))+'.closest("[data-action-folder]")'),false)
  await shot('palette')
  await click(child+' > summary')
  await wait(el(child)+'?.open===false')
  const search=value=>setValue(app.main,panel+role('search'),value)
  await search('归档')
  assert.equal(await ui('document.querySelectorAll(".ms-results .ms-action").length'),1)
  await search('读取数量')
  await wait(el(child)+'?.open && '+el(child+' '+second)+'?.getClientRects().length')
  assert.equal(await ui('!!'+el(results+custom('root'))+'?.getClientRects().length'),false)
  await search('')
  await wait(el(child)+'?.open===false && '+el(parent)+'.open')
  await click(child+' > summary')
  console.log('PASS nested folders, root action, duplicate names and temporary search expansion')
}
const star=action=>results+action+' + '+role('favorite')
async function flat(name,expected){
  await filter(name)
  const buttons='[...document.querySelectorAll("#ms-actions .ms-results .ms-action")]'
  const ids=await ui(buttons+'.map(b=>b.dataset.customAction||b.dataset.macroTool)')
  if(name==='favorites')assert.deepEqual(ids.sort(),[...expected].sort())
  else assert.deepEqual(ids,expected)
  assert.equal(await ui('!!'+el(results+'details')),false)
}
async function lists(title){
  await flat('favorites',['variable','calculate','second'])
  assert.ok((await ui(el(results+second)+'.textContent')).includes(title))
  for(const action of [variable,calculate,second])assert.equal(await ui(el(star(action))+'.ariaPressed'),'true')
  await shot('favorites')
  await flat('recent',['calculate','second','variable'])
  assert.ok((await ui(el(results+second)+'.textContent')).includes(title))
  await shot('recent')
}
try{
  assert.equal((await getTargets(port)).length,0,'test port occupied')
  await mkdir(path.dirname(library))
  await writeFile(library,JSON.stringify({version:1,items}))
  await open()
  await folders()
  for(const action of [variable,calculate,second]){
    assert.equal(await ui(el(star(action))+'.ariaPressed'),'false')
    await click(star(action))
    await wait(el(star(action))+'.ariaPressed==="true"')
  }
  assert.equal(await ui(cards),0)
  await flat('recent',[])
  await filter('all')
  for(const action of [calculate,variable,second,calculate]){
    await click(results+action)
    if(action===calculate){
      const field='.mc-steps > .mc-list > .mc-group:last-of-type [data-param="expression"]'
      await setValue(app.main,field,'6 * 7')
    }
  }
  await wait(cards+'===4')
  await lists('读取数量')
  console.log('PASS favorites without insertion and deduplicated recents across all three action types')
  const saved=await until('caller saved',async()=>{
    const data=await book()
    if(data.items.find(i=>i.id==='caller').steps.length===4)return data
  })
  await app.close()
  app=undefined
  Object.assign(saved.items.find(i=>i.id==='second'),{name:'读取已归档数量',parent:'orders'})
  await writeFile(macroFile(home,'library.json'),JSON.stringify(saved))
  await open()
  assert.equal(await ui(el(results+second)+'.closest("[data-action-folder]").dataset.actionFolder'),'orders')
  await lists('读取已归档数量')
  await filter('favorites')
  await click(star(second))
  await wait('!'+el(results+second))
  await flat('favorites',['variable','calculate'])
  await flat('recent',['calculate','second','variable'])
  assert.equal(await ui(el(star(second))+'.ariaPressed'),'false')
  assert.equal(await ui(cards),4)
  console.log('PASS restart, rename, move and independent removal from favorites')
  await filter('all')
  const jump='.ms-action[data-macro-tool="break"]'
  await click(star(jump))
  await click(results+'.ms-action[data-macro-tool="repeat_count"]')
  await click('[data-branch=body] > .mc-list > '+role('branch-add'))
  await filter('favorites')
  await click(results+jump)
  await wait(el('[data-branch=body] [data-action=break]')+'?.getClientRects().length')
  await filter('recent')
  assert.equal(await ui(el(results+jump)+'.disabled'),true)
  await click(results+second)
  await wait(cards+'===7')
  await until('saved loop and recent action',async()=>{
    const steps=(await book()).items.find(i=>i.id==='caller').steps
    return steps[4]?.branches?.body[0]?.kind==='break'&&steps[5]?.macroId==='second'
  })
  console.log('PASS favorite inserted into the selected branch, loop-only constraints and recent action insertion')
}finally{
  try{await app?.close()}finally{
    assert.equal(path.dirname(home),path.resolve(os.tmpdir()))
    assert.ok(path.basename(home).startsWith('rmt-palette-'))
    await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
