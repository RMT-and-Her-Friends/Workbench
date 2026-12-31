import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {argumentSizeIssue,controlOptions,defaults,validateArgs} from '../../packs/macro/fields.js'
import {targetIssue} from '../../packs/macro/target.js'
import {predicateIssue} from '../../packs/macro/predicate.js'
import {references,exportAction,importAction} from '../../packs/macro/action-compose.js'
import {replacementRows} from '../../packs/macro/replace-fields.js'
import {replacementChange,prepareReplacement} from '../../packs/macro/replace-change.js'

// A third-party tool with unrelated names uses the same conditional form.
const spec={
  group:'external',
  parameters:{type:'object',required:['source'],properties:{
    source:{type:'string'},
    format:{type:'string',enum:['plain','custom'],default:'plain'},
    option:{type:'string',minLength:1},
    size:{type:'integer',minimum:1,default:2}
  }},
  macro:{fieldWhen:{
    option:{field:'format',values:['custom'],required:true},
    size:{field:'format',values:['custom']}
  }}
}
const issue=args=>validateArgs({args:{source:'hello',...args}},spec)

test('external arguments follow host byte limits and defer variable sizes until execution',()=>{
  const limited={...spec,argumentKiB:16}
  const value='汉'.repeat(5400)+'\\'.repeat(86)
  const args={source:value}
  assert.equal(Buffer.byteLength(JSON.stringify(args)),16*1024+1)
  assert.match(validateArgs({args},limited),/16 KiB/)
  assert.equal(validateArgs({args},spec),'')
  assert.equal(validateArgs({args:{source:value.slice(0,-2)+'abc'}},limited),'')
  const dynamic={source:'a'.repeat(16330),more:[{$var:'参数.'+'变量'.repeat(32)}]}
  assert.ok(Buffer.byteLength(JSON.stringify(dynamic))>16*1024)
  assert.equal(validateArgs({args:dynamic},limited),'')
  assert.match(argumentSizeIssue(limited,{context:dynamic}),/16 KiB/)
  assert.equal(argumentSizeIssue(undefined,{context:dynamic}),'')
})

test('multi-scale images keep the original locator default and validate only explicit ratios',()=>{
  const locator=scales=>targetIssue({scope:'desktop',locators:[
    {type:'image',args:{template_path:'C:/fixture.png',scales}}
  ]})
  const spec={group:'vision',rawName:'find_scaled_image',parameters:{
    required:['scales'],properties:{scales:{type:'array',default:[0.75,1,1.25]}}}}
  const action=scales=>validateArgs({args:{scales}},spec)
  assert.equal(locator(undefined),'')
  assert.ok(action(undefined))
  assert.deepEqual(defaults(spec),{scales:[0.75,1,1.25]})
  for(const scales of [[0.25,1,4],[1.5]]){
    assert.equal(locator(scales),'')
    assert.equal(action(scales),'')
  }
  for(const scales of [null,[],[0.2],[4.01],['1'],Array(9).fill(1)]){
    assert.match(locator(scales),/倍率/)
    assert.match(action(scales),/倍率/)
  }
  assert.equal(action([{$var:'倍率'}]),'')
  assert.ok(locator([{$var:'倍率'}]))
})

test('control picker uses a complete ancestor chain only when needed or requested',()=>{
  const branch=name=>[
    {depth:1,control_type:'Group',name},
    {depth:2,control_type:'Pane'},
    {depth:3,control_type:'ToolBar',automation_id:'bar'},
    {depth:4,control_type:'Button',parent_id:'bar',name:'保存',enabled:true,can_invoke:true}
  ]
  const first=branch('订单'),second=branch('客户')
  const options=(list,full)=>controlOptions(list,'invoke_control',full)
  assert.equal(options(first)[0].selector.ancestors,undefined)
  const scoped=options(first,true)[0]
  assert.deepEqual(scoped.selector.ancestors,[
    {name:'订单',control_type:'Group'},{control_type:'Pane'},{automation_id:'bar',control_type:'ToolBar'}
  ])
  assert.match(scoped.path,/订单.*Pane.*bar/)
  assert.deepEqual(options([...first,...second])[0],scoped)
  second[0].name='订单'
  second[3].can_invoke=false
  second[3].offscreen=true
  const ambiguous=options([...first,...second])
  assert.equal(ambiguous.length,1)
  assert.ok(ambiguous[0].disabled)
  assert.match(ambiguous[0].note,/多个控件/)
  assert.ok(options(first.slice(1),true)[0].disabled)
  assert.deepEqual(options([{...first[3],depth:1}],true)[0].selector.ancestors,[])
})

test('control locators and action fields reject malformed paths before dispatch',()=>{
  const spec={plugin:'rmt-uia',server:'uia',group:'uia',rawName:'find_control',
    parameters:{properties:{ancestors:{type:'array'}}}}
  const check=ancestors=>{
    const args={name:'保存',ancestors}
    return [validateArgs({args},spec),targetIssue({scope:'foreground',locators:[{type:'control',args}]})]
  }
  for(const path of [null,[{}],[{name:' '}],[{parent_id:'wrong'}],Array(32).fill({name:'a'})])
    assert.ok(check(path).every(Boolean))
  for(const path of [undefined,[],[{control_type:'Pane'},{automation_id:'bar'}]])
    assert.deepEqual(check(path),['',''])
  const [action,locator]=check([{name:{$var:'名称'}}])
  assert.equal(action,'')
  assert.ok(locator)
})

test('conditional defaults and validation follow the selected enum even when omitted',()=>{
  assert.deepEqual(defaults(spec),{format:'plain'})
  assert.deepEqual(defaults(spec,{format:'custom'}),{format:'custom'})
  assert.deepEqual(defaults(spec,{format:{$var:'格式'}}),{format:{$var:'格式'}})
  assert.equal(issue({}),'')
  assert.match(issue({format:'custom'}),/必填/)
  assert.match(issue({format:'custom',option:''}),/至少/)
  assert.equal(issue({format:'custom',option:'x'}),'')
  assert.match(issue({format:'custom',option:'x',size:0}),/不能小于/)
})

test('screen mouse starts without branch defaults and validates action switches without losing values',()=>{
  const manifest=JSON.parse(readFileSync(new URL('../../packs/input/workbench.json',import.meta.url),'utf8'))
  const integer={type:'integer'}
  const mouse={group:'input',macro:manifest.toolMetadata['local.rmt.actions.v1']['input/screen_mouse'],parameters:{
    required:['action','x','y'],properties:{
      action:{type:'string',enum:['click','move','drag','scroll']},x:integer,y:integer,
      button:{type:'string',default:'left'},duration_ms:{...integer,default:0},
      to_x:integer,to_y:integer,axis:{type:'string'},steps:integer
    }
  }}
  const args=defaults(mouse)
  const check=()=>validateArgs({args},mouse)
  assert.deepEqual(args,{})
  Object.assign(args,{action:'move',x:-100,y:20})
  assert.equal(check(),'')
  args.action='scroll'
  assert.match(check(),/必填/)
  Object.assign(args,{steps:-1,axis:'horizontal'})
  assert.equal(check(),'')
  args.action='drag'
  Object.assign(args,{to_x:20,to_y:30})
  const drag={action:'drag',x:-100,y:20,to_x:20,to_y:30}
  assert.deepEqual(defaults(mouse,drag),drag)
  assert.deepEqual(defaults(mouse,{...drag,duration_ms:0}),{...drag,duration_ms:0})
  assert.match(check(),/不使用/)
  assert.equal(args.steps,-1)
  assert.equal(args.axis,'horizontal')
  delete args.steps
  delete args.axis
  assert.equal(check(),'')
  delete args.to_y
  assert.match(check(),/必填/)
  const previous={args:{action:'move',x:1,y:2,button:'left',duration_ms:0}}
  const original=structuredClone(previous)
  assert.match(validateArgs(previous,mouse),/不使用/)
  assert.deepEqual(previous,original)
})

test('unused arguments and drafts remain visible to validation without being discarded',()=>{
  const step={args:{source:'hi',option:{$var:'参数.内容'}}}
  const original=structuredClone(step)
  assert.match(validateArgs(step,spec),/不使用/)
  assert.deepEqual(step,original)
  assert.match(validateArgs({args:{source:'hi'},drafts:{size:'3e'}},spec),/有效数字/)
})

test('a bound selector defers the choice to the plugin without relaxing the schema',()=>{
  const format={$var:'设置.格式'}
  assert.equal(issue({format}),'')
  assert.equal(issue({format,option:'x'}),'')
  assert.match(issue({format,size:1.5}),/整数/)
  const mandatory=structuredClone(spec)
  mandatory.parameters.required.push('size')
  assert.deepEqual(defaults(mandatory),{format:'plain',size:2})
  assert.match(validateArgs({args:{source:'hi'}},mandatory),/必填/)
})

test('typed rows validate the selected variant and keep deferred values intact',()=>{
  const rows={group:'external',macro:{editors:{items:'rows'}},parameters:{properties:{
    items:{type:'array',items:{oneOf:[
      {type:'object',properties:{type:{const:'label'},value:{type:'string'}},required:['type','value']},
      {type:'object',properties:{type:{const:'count'},n:{type:'integer',minimum:1}},required:['type','n']}
    ]}}
  }}}
  const validate=items=>validateArgs({args:{items}},rows)
  const values=[{type:'label',value:{$var:'名称'}},{type:'count',n:3},{$var:'项目'}]
  const original=structuredClone(values)
  assert.equal(validate(values),'')
  assert.deepEqual(values,original)
  assert.match(validate([values[0],{type:'count'}]),/第 2 项.*必填/)
  assert.match(validate([{type:'count',n:0}]),/第 1 项.*不能小于/)
  assert.match(validate([{type:'invalid'}]),/项目类型无效/)
  assert.equal(validate({$var:'列表'}),'')
})

test('additional comparisons keep bindings separate from literals through sharing and replacement',()=>{
  const node={id:'test',kind:'if',left:'共享.标题',op:'matches',right:'^报告',join:'any',then:[],else:[],
    extra:[{left:'共享.旧',op:'contains',right:'旧文本'},
      {left:'共享.记录',op:'eq',right:{$var:'共享.旧'}},{left:'共享.字段',op:'missing',right:null}]}
  assert.equal(predicateIssue(node),'')
  assert.match(predicateIssue({...node,extra:Array(64).fill(node.extra[0])}),/64/)
  assert.match(predicateIssue({...node,extra:[{left:'记录',op:'matches',right:''}]}),/正则/)
  const item={kind:'macro',id:'source',name:'判断',action:{enabled:true,inputs:[]},steps:[node]}
  const data=exportAction({item,items:[item]})
  let serial=0
  const {action}=importAction({data,items:[],uuid:()=>String(++serial)})
  const copy=action.steps[0]
  assert.deepEqual(copy.extra,node.extra)
  assert.equal(copy.join,'any')
  const library={items:[action]}
  const rows=replacementRows(library.items,'旧').map(row=>({row,matches:row.matches}))
  assert.equal(rows.length,1)
  const change=replacementChange(rows,'新')
  prepareReplacement(library,change).apply()
  assert.equal(copy.extra[0].right,'新文本')
  prepareReplacement(library,change,'undo').apply()
  references(copy,path=>path.replace('共享.旧','共享.新'))
  assert.equal(copy.extra[0].right,'旧文本')
  assert.equal(copy.extra[0].left,'共享.新')
  assert.deepEqual(copy.extra[1].right,{$var:'共享.新'})
})

test('定位提供方同契约切换保留参数，预览不改备用定位或执行方式',async()=>{
  const {locatorReplacement}=await import('../../packs/macro/target.js')
  const provider=(plugin,major)=>({name:plugin,plugin,rawName:'find',server:plugin+'/server',group:'external',
    macroDefinition:plugin+'-v1',localOnly:true,readOnly:true,parameters:{properties:{text:{type:'string',default:'默认'}}},
    macro:{macro:true,locator:{space:'screen'},actionContract:{publisher:'sample',id:'screen.find',major}}})
  const a=provider('alpha',1),b=provider('beta',1),c=provider('newer',2)
  const original={type:'plugin',plugin:a.plugin,server:a.server,rawName:a.rawName,definition:a.macroDefinition,args:{text:'旧参数'}}
  const step={scope:'desktop',locators:[original,{type:'point',args:{x:1,y:2}}],timeoutMs:100}
  const saved=structuredClone(step)
  const plan=locatorReplacement(original,a,b)
  assert.equal(plan.next.args.text,'旧参数')
  assert.equal(plan.next.plugin,'beta')
  assert.equal(plan.preserve,true)
  assert.equal(locatorReplacement(original,a,c).preserve,false)
  assert.deepEqual(step,saved)
  step.locators[0]=plan.next
  assert.equal(targetIssue(step,[b]),'')
  assert.deepEqual(step.locators[1],saved.locators[1])
})
