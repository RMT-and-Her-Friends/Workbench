import test from 'node:test'
import assert from 'node:assert/strict'
import {inspectPackage,packImages,checkImages,unpackImages} from '../../packs/macro/package-resources.js'
import {macroToolSteps} from '../../packs/macro/action-links.js'
import {definitionMigration} from '../../packs/macro/definition-migration.js'

test('trigger policies and packages cover nested locator fallbacks without migrating implicit tools',()=>{
  const locator={type:'plugin',plugin:'test',server:'test/detect',rawName:'locate',definition:'ok',args:{}}
  const target={kind:'target',scope:'window',locators:[locator,{type:'control',args:{}},
    {type:'image',args:{scales:[1]}},{type:'text',args:{}},{type:'color',args:{}},{type:'point',args:{}}]}
  const steps=[{kind:'call',macroId:'child'}]
  const items=[{kind:'macro',id:'child',steps:[{kind:'inline',body:[target]}]}]
  const tools=macroToolSteps(steps,items)
  const expected=new Set(['list_windows','locate','find_control','invoke_control','find_scaled_image',
    'find_text','find_color_pattern','click_window'])
  assert.deepEqual(new Set(tools.map(t=>t.rawName)),expected)
  assert.deepEqual(new Set(inspectPackage(items,tools).dependencies.map(t=>t.name)),expected)
  assert.deepEqual(definitionMigration(items,[locator]).issues,[])
  target.disabled=true
  assert.deepEqual(macroToolSteps(steps,items),[])
  assert.deepEqual(macroToolSteps([{kind:'target',scope:'desktop',locators:[locator]}],[])
    .map(t=>t.rawName),['locate','screen_mouse'])
})

const file='/tmp/logo.jpg',other='/tmp/b.png'
const spec=(rawName,args)=>({kind:'tool',plugin:'rmt-vision',server:'vision',rawName,args})
const addon={plugin:'rmt-demo',server:'demo',rawName:'preview',definition:'v1',macro:{editors:{sample:'image-picker'}}}
const tools=[addon,{...spec('find_images'),blocked:true}]
const sample=()=>({items:[{kind:'macro',triggers:[{node:spec('find_images',{template_paths:[file,other]})}],
  steps:[
    {kind:'group',body:[spec('find_combination',{targets:[{type:'image',template_path:other}]})]},
    {kind:'flow',plugin:'rmt-basic',server:'basic',rawName:'wait_condition',args:{},branches:{yes:[]},
      probe:spec('find_scaled_image',{template_path:file,path:{$var:'frame'}})},
    {kind:'target',scope:'desktop',locators:[{type:'image',args:{template_path:file}}]},
    {kind:'tool',...addon,definition:'v0',args:{sample:file,note:file,comment:'/@rmt-package/1.png'}}
  ]}]})
const resource={png:'AA==',sha256:'1'.repeat(64)}
test('portable references include probes, nested rows, locators, monitor nodes and image editors only',()=>{
  const data=sample(),before=structuredClone(data)
  const info=inspectPackage(data.items,tools)
  assert.equal(info.dynamic,1)
  assert.equal(info.triggers,1)
  assert.equal(info.images.get(file).length,4)
  assert.equal(info.images.get(other).length,2)
  assert.deepEqual(new Set(info.dependencies.map(t=>t.issue)),new Set(['授权已禁止','定义已变更','状态待核对']))
  const {bundle,images}=packImages(data,tools,[file])
  assert.deepEqual(data,before)
  assert.deepEqual(images,[file])
  assert.deepEqual(checkImages(inspectPackage(bundle.items,tools).images,[resource]),[other])
  const [copy]=unpackImages(bundle.items,tools,[resource],['/tmp/new.png'])
  assert.deepEqual(copy.triggers[0].node.args.template_paths,['/tmp/new.png',other])
  assert.equal(copy.steps[1].probe.args.template_path,'/tmp/new.png')
  assert.equal(copy.steps[2].locators[0].args.template_path,'/tmp/new.png')
  assert.deepEqual(copy.steps[3].args,{sample:'/tmp/new.png',note:file,comment:'/@rmt-package/1.png'})
})
test('package payloads reject missing or orphaned images, ambiguous slots and unrelated file requests',()=>{
  const data=sample()
  const pack=packImages(data,tools,[other])
  const info=inspectPackage(pack.bundle.items,tools)
  assert.throws(()=>checkImages(info.images,[]))
  assert.throws(()=>checkImages(info.images,[resource,resource]))
  assert.throws(()=>checkImages(info.images,[{...resource,sha256:'bad'}]))
  assert.throws(()=>packImages(data,tools,['/elsewhere.png']))
  assert.throws(()=>packImages(data,tools,[file,file]))
  assert.throws(()=>packImages(pack.bundle,tools,[file]))
  assert.throws(()=>unpackImages(pack.bundle.items,tools,[resource],[]))
})
test('a missing extension retains its portable image input without interpreting nested literals',()=>{
  const item={kind:'macro',steps:[{kind:'tool',...addon,args:{sample:file,custom:{value:file}}}]}
  const {bundle}=packImages({items:[item]},[addon],[file])
  const [result]=unpackImages(bundle.items,[],[resource],['/tmp/installed.png'])
  assert.deepEqual(result.steps[0].args,{sample:'/tmp/installed.png',custom:{value:file}})
})

test('package checks distinguish plugin availability, exact service, tool and policy without guessing',()=>{
  const spec={plugin:'team',server:'team/scan',rawName:'read',group:'external',definition:'v1'}
  const plugin={name:'team',displayName:'扫描',enabled:true,servers:['scan','team']}
  const offline={id:'team/scan',online:false,error:'启动失败'}
  const online={id:'team/scan',online:true}
  const inspect=(p,services,tools=[],node=spec)=>inspectPackage([{kind:'macro',steps:[{...node,kind:'tool',args:{}}]}],
    tools,p===undefined?undefined:{plugins:p?[p]:[],servers:services}).dependencies[0]
  assert.equal(inspect().state,'unknown')
  assert.equal(inspect(null,[]).state,'missing')
  assert.equal(inspect({...plugin,enabled:false},[]).state,'disabled')
  assert.equal(inspect({...plugin,enabled:false,compatible:false},[]).state,'incompatible')
  const down=inspect(plugin,[{id:'team',online:true},offline],[spec])
  assert.equal(down.state,'offline')
  assert.equal(down.reason,'启动失败')
  assert.equal(inspect(plugin,[]).state,'offline')
  assert.equal(inspect(plugin,[online]).issue,'缺少工具')
  assert.equal(inspect(plugin,[online],[],{...spec,server:'scan'}).issue,'缺少服务')
  assert.equal(inspect(plugin,[online],[{...spec,blocked:true}]).state,'blocked')
  const ready=inspect(plugin,[{id:'team',online:false},online],[spec])
  assert.equal(ready.state,'ready')
  assert.equal(ready.displayName,'扫描')
  assert.equal(inspect(plugin,[offline,{id:'team',online:true}],[],{...spec,server:'team'}).issue,'缺少工具')
  assert.equal(inspect({...plugin,bundled:true},[{id:'scan',online:false}],[],{...spec,server:'scan'}).state,'offline')
})

test('a dependency recheck identifies changed bindings without rewriting definitions, steps or monitors',()=>{
  const spec={plugin:'demo',server:'demo',rawName:'read',group:'external',definition:'new'}
  const node={kind:'tool',...spec,args:{},definition:'old'}
  const items=[{kind:'macro',id:'caller',triggers:[{enabled:false,node:{...node,definition:undefined}}],
    steps:[{kind:'group',body:[{...node,disabled:true}]},{...node,definition:'new'}]},
    {kind:'macro',id:'second',steps:[{kind:'target',scope:'desktop',locators:[{...node,type:'plugin'}]}]}]
  const saved=structuredClone(items)
  const check=enabled=>inspectPackage(items,enabled?[spec]:[],{
    plugins:[{name:'demo',enabled,servers:['demo']}],servers:enabled?[{id:'demo',online:true}]:[]
  }).dependencies[0]
  assert.equal(check(false).state,'disabled')
  const result=check(true)
  assert.equal(result.state,'changed')
  assert.deepEqual(result.changes,[
    {owner:'caller',location:'触发器 1',role:'probe',recorded:false},
    {owner:'caller',location:'步骤 1.A1',role:'step',recorded:true},
    {owner:'second',location:'步骤 1',role:'locator',recorded:true},
  ])
  assert.deepEqual(items,saved)
})

test('独立动作离线时按已保存的图片字段随包导出和恢复',async()=>{
  const {captureForm}=await import('../../packs/macro/tool-definition.js')
  const node={kind:'tool',plugin:addon.plugin,server:addon.server,rawName:addon.rawName,definition:'v1',args:{sample:file,note:file}}
  captureForm(node,{...addon,parameters:{properties:{sample:{type:'string'},note:{type:'string'}}}})
  const data={items:[{kind:'macro',steps:[node]}]}
  const {bundle}=packImages(data,[],[file])
  const copy=unpackImages(bundle.items,[],[resource],[other])
  assert.deepEqual(copy[0].steps[0].args,{sample:other,note:file})
  const next=[{...addon,definition:'v2',macro:{editors:{note:'image-picker'}}}]
  const changed=packImages(data,next,[file])
  assert.equal(changed.bundle.items[0].steps[0].args.note,file)
  assert.deepEqual(unpackImages(changed.bundle.items,next,[resource],[other])[0].steps[0].args,{sample:other,note:file})
})

test('同图多处引用可独立更新或勾选共享版本，原宏不随预览改变',async()=>{
  const {imageReplacement}=await import('../../packs/macro/package-resources.js')
  const library={items:['a','b'].map(id=>({kind:'macro',id,steps:[spec('find_image',{template_path:file})]}))}
  const paths=items=>items.map(m=>m.steps[0].args.template_path)
  const one=imageReplacement(library,[],file,new Set([1]),other)
  assert.deepEqual(paths(one.draft.items),[file,other])
  assert.deepEqual([...one.owners],['b'])
  const both=imageReplacement(library,[],file,new Set([0,1]),other)
  assert.deepEqual(paths(both.draft.items),[other,other])
  const linked=imageReplacement(library,[],file,new Set([1]),other,true)
  assert.deepEqual(paths(linked.draft.items),[other,other])
  assert.deepEqual(paths(library.items),[file,file])
})
