import test from 'node:test'
import assert from 'node:assert/strict'
import {generateKeyPairSync} from 'node:crypto'
import {spawnSync} from 'node:child_process'
import {mkdtempSync,readFileSync,readdirSync,rmSync} from 'node:fs'
import path from 'node:path'
import os from 'node:os'
import {fileURLToPath} from 'node:url'

const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const pem=privateKey.export({type:'pkcs8',format:'pem'})
const spki=publicKey.export({type:'spki',format:'pem'})
const raw=Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64')
const wrong=generateKeyPairSync('ed25519').privateKey.export({type:'pkcs8',format:'pem'})
const cli=fileURLToPath(new URL('../tools/actions-sign.mjs',import.meta.url))

function run(cwd,args,pub,key){
  const result=spawnSync(process.execPath,[cli,...args],{cwd,encoding:'utf8',env:{
    ...process.env,RELEASE_PRIVATE_KEY:key,RELEASE_PUBLIC_KEY:pub,
    GITHUB_ENV:path.join(cwd,'runner-env'),TEMP:cwd,TMP:cwd,TMPDIR:cwd
  }})
  assert.ifError(result.error)
  for(const value of [raw,spki,pem,wrong])
    assert(!(result.stdout+result.stderr).includes(value.split('\n')[1]||value))
  return result.status
}

test('Actions rejects wrong or missing signing keys without logging them',t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-keys-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  for(const pub of [spki,raw])assert.equal(run(dir,['verify'],pub,pem),0)
  for(const [pub,key] of [[raw,wrong],[raw,''],['',pem],[pem,pem]])
    assert.equal(run(dir,['verify'],pub,key),1)
  assert.deepEqual(readdirSync(dir),[])
})

test('Actions pins only the public key and removes temporary PEM on failure',t=>{
  const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-keys-'))
  t.after(()=>rmSync(dir,{recursive:true,force:true}))
  assert.equal(run(dir,['pin'],spki,''),0)
  assert.equal(readFileSync(path.join(dir,'runner-env'),'utf8'),'RMT_RELEASE_PUBLIC_KEY='+raw+'\n')
  // No package input or signing tools in the isolated directory.
  assert.equal(run(dir,['sign','beta'],raw,pem),1)
  assert.deepEqual(readdirSync(dir),['runner-env'])
})
