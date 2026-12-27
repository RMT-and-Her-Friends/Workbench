import test from 'node:test'
import assert from 'node:assert/strict'
import {inspectPackage,packImages,checkImages,unpackImages} from '../ui/macro/package-resources.js'
import {macroToolSteps} from '../ui/macro/action-links.js'
import {definitionMigration} from '../ui/macro/definition-migration.js'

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
  assert.deepEqual(new Set(info.dependencies.map(t=>t.issue)),new Set(['不可用','定义已变更','未安装或未启用']))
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
