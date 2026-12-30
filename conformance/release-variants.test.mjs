import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import test from 'node:test'
import {distributionVariant,targetName,upgradeRange,validateVariants} from '../tools/release-variants.mjs'

const windows={os:'windows',arch:'x64'},linux={os:'linux',arch:'arm64'}
const item=(platform,path,fields={})=>({name:'sample',version:'1.0.0',origin:'community',requires:{platform},path,...fields})
const index=(...items)=>validateVariants({schema:2,platform:'variants',items})

test('updater compatibility includes the transition without relaxing old deliveries',()=>{
  assert.equal(upgradeRange('0.9.2','0.9.1'),'>=0.9.1, <1.0.0')
  assert.equal(upgradeRange('0.9.7'),'>=0.9.5, <1.0.0')
  assert.equal(upgradeRange('0.10.0'),'>=0.9.7, <1.0.0')
  for(const version of ['1.0.0','1.0.1','1.1.0-rc.1']){
    assert.equal(upgradeRange(version),'>=0.9.7, <2.0.0')
    assert.equal(upgradeRange(version,'0.9.1'),'>=0.9.7, <2.0.0')
  }
  assert.throws(()=>upgradeRange('2.0.0'),/updater range/)
})

test('the new shells, workspaces and providers each select only the supported host major',()=>{
  for(const dir of ['workbench','macro','chat','macro-service','ai-service','model-service','model-settings','macro-adapter','examples/compact-workbench']){
    const doc=JSON.parse(readFileSync(new URL('../packs/'+dir+'/plugin.json',import.meta.url)))
    const {requires}=doc.extensions['local.rmt.workbench']
    const effects=dir==='macro-service'||dir==='ai-service'
    const shapes=effects||dir==='model-service'||dir==='macro-adapter'
    const bindings=['macro','chat','macro-service','model-service','model-settings','macro-adapter'].includes(dir)
    assert.equal(requires.capabilities?.includes('services.bindings.v1')??false,bindings,dir)
    assert.equal(requires.host,shapes||bindings?'>=1.2.0, <2.0.0':'>=1.0.0, <2.0.0',dir)
    assert.equal(requires.capabilities?.includes('tools.operationEvidence.v1')??false,effects,dir)
    assert.equal(requires.capabilities?.includes('services.shapes.v2')??false,shapes,dir)
  }
})

test('v1 targets Windows x64, while v2 binds portable ZIPs without changing their manifests',()=>{
  const requires=Object.freeze({host:'>=0.10.0',platform:{optionalDesktop:['input.recording']}})
  assert.deepEqual(distributionVariant(requires,windows,false),{requires,suffix:'windows-x64'})
  assert.throws(()=>distributionVariant(requires,linux,false),/--variants/)
  const variant=distributionVariant(requires,linux,true)
  assert.deepEqual(variant.requires,{...requires,platform:{...requires.platform,...linux}})
  assert.match(variant.suffix,/^linux-arm64-[a-f0-9]{12}$/)
  assert.throws(()=>distributionVariant(variant.requires,windows,true),/manifest/)
  assert.throws(()=>targetName({os:['windows'],arch:'x64'}),/target/)
  assert.throws(()=>targetName({os:'windows',arch:'x86/64'}),/target/)
})

test('a channel cannot mix versions, origins, duplicate paths or equivalent selection conditions',()=>{
  const a=item(windows,'one'), b=item(linux,'two')
  index(a,b)
  assert.throws(()=>validateVariants({schema:1,platform:'windows-x64',items:[a,b]}),/Inconsistent/)
  assert.throws(()=>index(a,{...b,version:'2.0.0'}),/Inconsistent/)
  assert.throws(()=>index(a,{...b,origin:'official'}),/Inconsistent/)
  assert.throws(()=>index(a,{...b,path:a.path}),/Duplicate/)
  assert.throws(()=>index(a,item({...windows,optionalDesktop:['screen.capture']},'extra')),/Duplicate/)
  const before={platform:{...windows,desktop:['a','b']},capabilities:['x','y']}
  const after={platform:{...windows,desktop:['b','a']},capabilities:['y','x']}
  assert.throws(()=>index({...a,requires:before},{...b,requires:after}),/Duplicate/)
  assert.throws(()=>index(item({os:'linux'},'three')),/target/)
})

test('the community example declares the same Node requirement offline and in either signed schema',()=>{
  const doc=JSON.parse(readFileSync(new URL('../packs/examples/text-utils/plugin.json',import.meta.url)))
  const {requires}=doc.extensions['local.rmt.workbench']
  assert.equal(requires.runtime.node,'>=22')
  for(const variants of [false,true])assert.deepEqual(distributionVariant(requires,windows,variants).requires.runtime,requires.runtime)
})
