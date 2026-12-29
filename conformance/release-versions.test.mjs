import test from 'node:test'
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
