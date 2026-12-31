import test from 'node:test'
import assert from 'node:assert/strict'
import {stepChanges,callerIndex} from '../../packs/macro/version-diff.js'

const tool=args=>({id:'write',kind:'tool',plugin:'demo',server:'server',rawName:'write',args})
const note=(id,text)=>({id,kind:'comment',note:text})
const group=(...body)=>({kind:'group',id:'g',title:'整理',body})
const call=macroId=>({kind:'call',id:'call',macroId,args:{}})

test('only the changed nested output is reported, in current to restored order',()=>{
  const a=tool({path:'D:\\今天',config:{items:[{outputDir:'D:\\新版',count:1}]}})
  const b=tool({config:{items:[{count:1,outputDir:'D:\\旧版'}]},path:'D:\\今天'})
  const steps=node=>[group({kind:'try',id:'t',body:[],catch:[node],finally:[]})]
  const diff=stepChanges(steps(a),steps(b))
  assert.equal(diff.length,1)
  assert.equal(diff[0].from.order,'1.A1.B1')
  assert.deepEqual(diff[0].fields,[{path:['args','config','items','0','outputDir'],
    before:'D:\\新版',after:'D:\\旧版',masked:false}])
  assert.deepEqual(stepChanges(steps(a),steps(structuredClone(a))),[])
})

test('an insertion or deletion does not turn subsequent siblings into edits',()=>{
  const a=note('a','一'),b=note('b','二'),c=note('c','三')
  const diff=stepChanges([a,b,c],[note('n','新'),a,c])
  assert.deepEqual(diff.map(d=>[d.id,d.from?.order,d.to?.order]),[['n',undefined,'1'],['b','2',undefined]])
  assert.ok(diff.every(d=>d.fields.find(f=>f.path[0]==='note').masked))
  assert.deepEqual(stepChanges([a,b],[b,a]).map(d=>[d.id,d.moved]),[['b',true],['a',true]])
  const branch=(yes,no)=>[{kind:'if',id:'if',then:yes,else:no}]
  const [move]=stepChanges(branch([a],[]),branch([],[a]))
  assert.deepEqual([move.from.order,move.to.order,move.moved,move.fields],['1.A1','1.B1',true,[]])
})

test('probe fields, new and removed arguments, null and empty collections are distinct',()=>{
  const flow=args=>[{kind:'flow',id:'search',branches:{done:[]},probe:tool(args)}]
  const [change]=stepChanges(flow({empty:[],keep:false,dropped:null}),flow({keep:false,added:0}))
  assert.deepEqual(change.fields.map(f=>[f.path.join('.'),f.before,f.after]),[
    ['probe.args.empty',[],undefined],['probe.args.dropped',null,undefined],['probe.args.added',undefined,0],
  ])
})

test('credential values, commands, notes and unknown strings stay masked while output paths remain visible',()=>{
  const args={token:'D:\\token-file',api_key:'abc',headers:{Authorization:'Bearer anything'},
    command:'/bin/login',content:'private',custom:'unknown',pin:1234,path:'https://host/file?key=1',
    output_dir:'result',输出目录:'另一个目录',count:7}
  const [change]=stepChanges([tool({})],[tool(args)])
  assert.deepEqual(change.fields.filter(f=>!f.masked).map(f=>f.path.at(-1)),['output_dir','输出目录','count'])
  const variable=(name,value)=>[{kind:'variable',id:'var',name,op:'set',scope:'local',value}]
  const masked=(name,before,after)=>stepChanges(variable(name,before),variable(name,after))[0].fields[0].masked
  assert.equal(masked('密码',1234,5678),true)
  assert.equal(masked('输出目录','out','archive'),false)
  assert.equal(masked('输出目录','out','https://user:pass@host/file'),true)
})

test('active direct and indirect callers are deduplicated, including cycles and restored dependencies',()=>{
  const macro=(id,...steps)=>({id,kind:'macro',name:'同名',steps})
  const lookup=callerIndex([
    macro('main',call('top')),macro('manual',group(call('main')),call('main')),
    macro('top',call('manual')),macro('paused',{...group(call('main')),disabled:true}),
    macro('inline',{kind:'inline',id:'inline',macroId:'main',body:[]}),
    macro('data',tool({steps:[call('main')]})),macro('other',call('child')),
  ])
  assert.deepEqual(lookup(['main']).map(c=>[c.owner.id,c.order,c.target]),[
    ['manual','1.A1','main'],['top','1','manual'],
  ])
  assert.deepEqual(lookup(['main','child']).map(c=>c.owner.id),['manual','other','top'])
})
