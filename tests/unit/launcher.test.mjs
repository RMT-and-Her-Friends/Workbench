import assert from 'node:assert/strict'
import test from 'node:test'
import {launcherConfig,launcherState,macroLabels,resolveLauncher,wheelPosition,wheelSize} from '../../packs/macro/launcher-model.js'

test('macro paths are disambiguated by ID only when duplicated',()=>{
  const items=['A / 同名','B / 同名','A / 同名'].map((path,id)=>({kind:'macro',id:String(id),path}))
  items.push({kind:'folder',id:'f',path:'B / 同名'})
  assert.deepEqual([...macroLabels(items,item=>item.path)],[['0','A / 同名 · 0'],['1','B / 同名'],['2','A / 同名 · 2']])
})

test('launcher stores layout, ordered macro and preset IDs and labels without argument values',()=>{
  const entries=[{id:'a',presetId:'weekend',preset:'周末'},{id:'b'},{id:'a'},
    {id:'a',preset:'周末'},{id:'a',presetId:'replacement',preset:'周末'},{id:'b',presetId:'weekend'}]
  const saved=launcherConfig({layout:'wheel',secret:'x',entries:[
    {...entries[0],args:{password:'secret'},grant:true},...entries,
    {id:'a',presetId:'weekend',preset:'旧名'},{id:'c',presetId:42,preset:'周末'},
    {id:'c',presetId:'  '},{id:'c',presetId:null},
    {id:'a',preset:null},{id:'c',preset:''},{id:42},null,{},'c'
  ]})
  assert.deepEqual(saved,{layout:'wheel',entries})
  assert.deepEqual(launcherConfig(JSON.parse(JSON.stringify(saved))),saved)
  for(const value of [undefined,{},null,{layout:'__proto__',entries:'oops'},{layout:{toString:'x'}}]){
    assert.deepEqual(launcherConfig(value),{layout:'buttons',entries:[]})
  }
})

test('a label never binds a preset, even when both sides lack IDs',()=>{
  const item={kind:'macro',id:'m',name:'日报',action:{enabled:false,
    inputs:[{name:'份数',type:'number',required:true}],presets:[{name:'双份',args:{份数:2}}]}}
  const book=new Map([['m',item],['other',{...item,id:'other'}]])
  const entry={id:'m',preset:'双份'}
  const resolve=()=>resolveLauncher(entry,book)
  assert.match(resolve().error,/重新绑定/)
  assert.equal(resolve().args,undefined)
  item.action.presets[0].id='identified'
  assert.match(resolve().error,/重新绑定/)
  assert.equal(resolve().args,undefined)
  entry.presetId='identified'
  assert.deepEqual(resolve(),{item,preset:'双份',args:{份数:2},prompt:false})
  assert.deepEqual(resolveLauncher({id:'m'},book),{item,prompt:true})
  item.name='月报'
  item.action.presets[0].args={份数:4}
  assert.equal(resolve().args.份数,4)
  item.action.inputs.push({name:'日期',type:'text',required:true})
  assert.equal(resolve().prompt,true)
  assert.equal(resolve().args.份数,4)
  delete item.action.presets[0].id
  assert.ok(resolve().error)
  assert.equal(resolve().args,undefined)
  book.delete('m')
  assert.ok(resolve().error)
  book.set('m',{id:'m',kind:'folder'})
  assert.ok(resolve().error)
})

test('preset IDs survive renames, label swaps, reordering and a preference reload',()=>{
  const first={id:'first',name:'一份',args:{份数:1}},second={id:'second',name:'两份',args:{份数:2}}
  const item={kind:'macro',id:'m',action:{enabled:true,inputs:[{name:'份数',type:'number'}],presets:[first,second]}}
  const book=new Map([['m',item]])
  const entries=[first,second].map(p=>({id:'m',presetId:p.id,preset:p.name}))
  first.name='改名'
  assert.equal(resolveLauncher(entries[0],book).preset,'改名')
  first.name='两份'
  first.args.份数=7
  second.name='一份'
  item.action.presets.reverse()
  const saved=launcherConfig(JSON.parse(JSON.stringify({entries})))
  const resolved=saved.entries.map(entry=>resolveLauncher(entry,book))
  assert.deepEqual(resolved.map(r=>[r.preset,r.args.份数]),[['两份',7],['一份',2]])
  assert.equal(resolveLauncher({id:'m',presetId:'first'},book).args.份数,7)
})

test('a deleted preset cannot be resolved by name or another macro with the same preset ID',()=>{
  const action=id=>({enabled:true,inputs:[],presets:[{id,name:'原名',args:{}}]})
  const item={kind:'macro',id:'m',action:action('new')}
  const book=new Map([['m',item],['other',{kind:'macro',id:'other',action:action('old')}]])
  const entry={id:'m',presetId:'old',preset:'原名'}
  for(const replacement of ['new',undefined]){
    item.action=action(replacement)
    const result=resolveLauncher(entry,book)
    assert.equal(result.error,'预设已移除')
    assert.equal(result.args,undefined)
  }
})

test('launcher status follows root task transitions, including approval, repair and stop races',()=>{
  assert.equal(launcherState(),'idle')
  assert.equal(launcherState({}),'running')
  assert.equal(launcherState({checking:true}),'checking')
  assert.equal(launcherState({debug:{state:'paused'}}),'paused')
  const job={pauseState:'pausing'}
  assert.equal(launcherState(job),'pausing')
  job.approval={}
  assert.equal(launcherState(job),'approval')
  delete job.approval
  job.pauseState='paused'
  assert.equal(launcherState(job),'paused')
  job.repair={}
  assert.equal(launcherState(job),'repair')
  job.stopping=true
  assert.equal(launcherState(job),'stopping')
  job.state='stopped'
  assert.equal(launcherState(job),'stopped')
})

test('wheel keeps complete and partial pages within bounds without overlapping buttons',()=>{
  for(let count=1;count<=wheelSize;count++){
    const placed=[]
    for(let i=0;i<count;i++){
      const {left,top}=wheelPosition(i,count)
      const x=parseFloat(left),y=parseFloat(top)
      assert.ok(x>=14.5&&x<=85.5&&y>=11&&y<=89)
      for(const point of placed)assert.ok(Math.abs(x-point.x)>=29||Math.abs(y-point.y)>=22)
      placed.push({x,y})
    }
  }
})
