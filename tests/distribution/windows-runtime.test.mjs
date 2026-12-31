import assert from 'node:assert/strict'
import {existsSync,mkdirSync,mkdtempSync,readdirSync,rmSync,writeFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {execFileSync,spawnSync} from 'node:child_process'
import {tmpdir} from 'node:os'
import path from 'node:path'
import test from 'node:test'
import {runtimeFiles} from '../../tools/build/windows-runtime.mjs'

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

test('publishing a host ZIP binds every entry to the checked bytes, even on replacement at the same path',
  {skip:process.platform!=='win32'},t=>{
    const root=mkdtempSync(path.join(tmpdir(),'rmt-package-'))
    t.after(()=>rmSync(root,{recursive:true,force:true}))
    const zip=path.join(root,'workbench.zip')
    const names=['rmt-workbench.exe','rmt-updater.exe','docs/资料.md']
    const files=names.map((name,i)=>{
      const file=path.join(root,'source-'+i)
      const bytes=Buffer.from('checked-'+i)
      writeFileSync(file,bytes)
      return {name,file,sha256:createHash('sha256').update(bytes).digest('hex')}
    })
    const build=()=>spawnSync('pwsh.exe',['-NoProfile','-NonInteractive','-File',path.resolve('tools/build/package-host.ps1')],{
      windowsHide:true,encoding:'utf8',input:Buffer.from(JSON.stringify({zip,files})).toString('base64')})
    writeFileSync(files[1].file,'changed-1')
    const failed=build()
    assert.notEqual(failed.status,0)
    assert.match(failed.stderr,/rmt-updater\.exe/)
    assert.equal(existsSync(zip),false)
    assert.equal(readdirSync(root).length,3)
    writeFileSync(files[1].file,'checked-1')
    const success=build()
    assert.equal(success.status,0,success.stderr)
    // Windows tar may reject a UTF-8 name outside the runner's active code
    // page, even when extracting an unrelated ASCII entry. Verify all names.
    const read=()=>JSON.parse(execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-Command',`
      $ErrorActionPreference='Stop'
      [Console]::OutputEncoding=[Text.Encoding]::UTF8
      $zip=[IO.Compression.ZipFile]::OpenRead($env:RMT_TEST_ARCHIVE)
      try {
        $zip.Entries | ForEach-Object {
          $reader=[IO.StreamReader]::new($_.Open())
          try { [PSCustomObject]@{name=$_.FullName;contents=$reader.ReadToEnd()} }
          finally { $reader.Dispose() }
        } | ConvertTo-Json -AsArray -Compress
      } finally { $zip.Dispose() }
    `],{windowsHide:true,encoding:'utf8',env:{...process.env,RMT_TEST_ARCHIVE:zip}}))
    const expected=names.map((name,i)=>({name,contents:'checked-'+i}))
    assert.deepEqual(read(),expected)
    assert.notEqual(build().status,0)
    assert.deepEqual(read(),expected)
    assert.equal(readdirSync(root).length,4)
  })
