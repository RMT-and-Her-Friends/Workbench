import assert from 'node:assert/strict'
import {mkdirSync,mkdtempSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {runtimeFiles} from '../tools/windows-runtime.mjs'

function fixture(t) {
  const root=mkdtempSync(path.join(tmpdir(),'rmt-redist-'))
  t.after(()=>rmSync(root,{recursive:true,force:true}))
  return function dll(version,arch,name,machine) {
    const dir=path.join(root,version,arch,'Microsoft.VC145.CRT')
    mkdirSync(dir,{recursive:true})
    const pe=Buffer.alloc(96)
    pe.write('MZ')
    pe.writeUInt32LE(64,60)
    pe.write('PE',64)
    pe.writeUInt16LE(machine,68)
    writeFileSync(path.join(dir,name),pe)
    return path.join(root,version)
  }
}

test('the workbench stages one architecture-matched CRT set without mixing versions',t=>{
  const dll=fixture(t)
  const a=dll('a','x64','vcruntime140.dll',0x8664)
  const b=dll('b','x64','vcruntime140_1.dll',0x8664)
  assert.throws(()=>runtimeFiles('x64',[a,b]),/Missing MSVC/)
  dll('a','x64','vcruntime140_1.dll',0x14c)
  assert.throws(()=>runtimeFiles('x64',[a]),/Missing MSVC/)
  dll('b','x64','vcruntime140.dll',0x8664)
  dll('b','x64','unrelated.dll',0x8664)
  assert.deepEqual(runtimeFiles('x64',[a,b]),['vcruntime140.dll','vcruntime140_1.dll']
    .map(name=>path.join(b,'x64','Microsoft.VC145.CRT',name)))
})

test('a 32-bit build needs only the base runtime',t=>{
  const x86=fixture(t)('x86-only','x86','vcruntime140.dll',0x14c)
  assert.deepEqual(runtimeFiles('x86',[x86]).map(file=>path.basename(file)),['vcruntime140.dll'])
})
