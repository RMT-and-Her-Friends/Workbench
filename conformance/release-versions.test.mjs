import test from 'node:test'
import {readFileSync} from 'node:fs'
import {sourceInventory,fingerprint} from '../tools/release-sources.mjs'
import assert from 'node:assert/strict'
import {bundleFingerprint,compareRelease,compareVersions} from '../tools/check-release-versions.mjs'

const pkg=(version,digit,bundled=true)=>({version,sha256:digit.repeat(64),bundled})
const host='rmt-workbench'
const baseline={[host]:pkg('0.9.7','a'),editor:pkg('1.5.0','b')}
const current=editor=>new Map([[host,baseline[host]],['editor',editor]])

test('release checks use SemVer precedence, including prereleases and ignored build labels',()=>{
  assert.equal(compareVersions('1.10.0','1.9.0'),1)
  assert.equal(compareVersions('1.0.0-rc.10','1.0.0-rc.2'),1)
  assert.equal(compareVersions('1.0.0','1.0.0-rc.1'),1)
  assert.equal(compareVersions('1.0.0+new','1.0.0+old'),0)
  assert.throws(()=>compareVersions('1.0.0-01','1.0.0'))
  for(const version of ['1.5.0','1.5.0+build','1.5.0-rc.1','1.4.9'])
    assert.throws(()=>compareRelease(current(pkg(version,'c')),baseline),/editor/)
})

test('a plugin-only release does not advance the full archive identity',()=>{
  const previousBundle=bundleFingerprint(current(baseline.editor))
  const next=pkg('1.6.0','c')
  assert.deepEqual(compareRelease(current(next),baseline,{only:'editor'}),['editor'])
  const recorded={...baseline,editor:next}
  assert.throws(()=>compareRelease(current(next),recorded,{bundle:true,previousBundle}),/宿主版本/)
  const both=current(next).set(host,pkg('0.9.8','d'))
  assert.deepEqual(compareRelease(both,recorded,{bundle:true,previousBundle}),[host])
  assert.throws(()=>compareRelease(both,recorded,{only:'missing'}),/未登记/)
})

test('frozen migration data is independent of current plugin files and definitions',()=>{
  const inventory=sourceInventory()
  const {entries}=inventory.get(host),before=fingerprint(entries)
  const paths=['workspace-storage','service-storage','metadata-requirements','default-trees','profile-entries'].map(name=>'migrations/'+name+'.json')
  assert.ok(![...entries.keys()].some(path=>/^packs\/(chat|macro|ai-service|macro-service)\//.test(path)))
  assert.ok(inventory.get('rmt-macro-service').entries.has('packs/macro-service/saved-definitions.json'))
  const rules=JSON.parse(readFileSync(new URL('../migrations/workspace-storage.json',import.meta.url)))
  assert.deepEqual(rules['rmt-chat'].prefixes,['ai.drafts.v1.'])
  assert.ok(rules['rmt-macro'].keys.includes('sidebar.macroActions'))
  const prior={...baseline[host],sha256:before}
  function assertChanged(changed){
    const next={...prior,sha256:fingerprint(changed)}
    assert.notEqual(next.sha256,before)
    assert.throws(()=>compareRelease(new Map([[host,next]]),{[host]:prior}),/rmt-workbench/)
  }
  for(const path of paths){
    assert.ok(entries.has(path),path)
    assertChanged(new Map(entries).set(path,'{}'))
    const removed=new Map(entries)
    removed.delete(path)
    assertChanged(removed)
    for(const [name,pkg] of inventory)if(name!==host)assert.ok(!pkg.entries.has(path),name+' '+path)
  }
})

test('native tool extension declarations are required inputs of the provider only',()=>{
  const inventory=sourceInventory()
  const source='packs/basic/workbench.json'
  assert.ok(inventory.get('rmt-basic').entries.has(source))
  assert.ok(!inventory.has('rmt-ai-service'))
  for(const name of ['rmt-workbench','rmt-macro-service']){
    assert.ok(!inventory.get(name).entries.has(source),name)
  }
  assert.ok(inventory.get('rmt-macro-service').entries.has('packs/macro-service/saved-definitions.json'))
  assert.ok(!inventory.get('rmt-workbench').entries.has('packs/macro-service/saved-definitions.json'))
})
