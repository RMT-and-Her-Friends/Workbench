import assert from 'node:assert/strict'
import test from 'node:test'
import {launcherConfig,launcherState,resolveLauncher,wheelPosition,wheelSize} from '../ui/macro/launcher-model.js'

test('launcher stores layout, ordered macro IDs and preset names without argument values',()=>{
  const entries=[{id:'a',preset:'周末'},{id:'b'},{id:'a'}]
  const saved=launcherConfig({layout:'wheel',secret:'x',entries:[
    {...entries[0],args:{password:'secret'},grant:true},...entries,
    {id:'a',preset:null},{id:'c',preset:''},{id:42},null,{},'c'
  ]})
  assert.deepEqual(saved,{layout:'wheel',entries})
  assert.deepEqual(launcherConfig(JSON.parse(JSON.stringify(saved))),saved)
  for(const value of [undefined,{},null,{layout:'__proto__',entries:'oops'},{layout:{toString:'x'}}]){
    assert.deepEqual(launcherConfig(value),{layout:'buttons',entries:[]})
  }
})

test('shortcuts follow ID and current named preset, never a namesake, folder or fallback preset',()=>{
  const item={kind:'macro',id:'m',name:'日报',action:{enabled:false,
    inputs:[{name:'份数',type:'number',required:true}],presets:[{name:'双份',args:{份数:2}}]}}
  const book=new Map([['m',item],['other',{...item,id:'other'}]])
  const entry={id:'m',preset:'双份'}
  const resolve=()=>resolveLauncher(entry,book)
  assert.deepEqual(resolve(),{item,args:{份数:2},prompt:false})
  assert.deepEqual(resolveLauncher({id:'m'},book),{item,prompt:true})
  item.name='月报'
  item.action.presets[0].args={份数:4}
  assert.equal(resolve().args.份数,4)
  item.action.inputs.push({name:'日期',type:'text',required:true})
  assert.equal(resolve().prompt,true)
  assert.equal(resolve().args.份数,4)
  item.action.presets[0].name='改名'
  assert.ok(resolve().error)
  assert.equal(resolve().args,undefined)
  book.delete('m')
  assert.ok(resolve().error)
  book.set('m',{id:'m',kind:'folder'})
  assert.ok(resolve().error)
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
