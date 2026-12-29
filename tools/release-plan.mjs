// Offline preflight and ordered GitHub CLI commands. Never calls gh.
import {readFileSync,readdirSync} from 'node:fs'
import {createHash,createPublicKey,verify} from 'node:crypto'
import path from 'node:path'
import assert from 'node:assert/strict'
import {validateVariants} from './release-variants.mjs'
const [dir,repo='RMT-and-Her-Friends/Workbench']=process.argv.slice(2)
assert.match(repo,/^[\w.-]+\/[\w.-]+$/)
const pin=Buffer.from(process.env.RMT_RELEASE_PUBLIC_KEY||'','base64')
assert.equal(pin.length,32,'Pin the production public key before preflight')
const key=createPublicKey({key:{kty:'OKP',crv:'Ed25519',x:pin.toString('base64url')},format:'jwk'})
const indexes=[],packages=new Map()
for(const tag of readdirSync(dir).filter(s=>s.startsWith('rmt-'))){
  const rel=tag+'/index.json'
  const {payload,signature}=JSON.parse(readFileSync(path.join(dir,rel)))
  assert(verify(null,Buffer.from('RMTINDEX1\n'+payload),key,Buffer.from(signature,'base64')))
  const doc=JSON.parse(payload)
  assert.equal(doc.test,false,'Test releases cannot be published')
  assert.equal(doc.draft,process.env.RMT_PRIVATE_DRAFT,'Unexpected private draft')
  validateVariants(doc)
  assert.match(tag,/^rmt-(frontend|plugins|workbench)-(stable|beta)$/)
  assert.equal(tag,'rmt-'+doc.scope+'-'+doc.channel)
  for(const item of doc.items){
    assert.match(item.path,/^pkg-[\w.+-]+\/[\w+-][\w.+-]+$/)
    const bytes=readFileSync(path.join(dir,item.path))
    assert.equal(bytes.length,item.size)
    assert.equal(createHash('sha256').update(bytes).digest('hex'),item.sha256)
    if(item.kind==='frontend'||(item.kind==='plugin'&&item.origin!=='community')){
      assert(item.path.endsWith('.rmtplugin'))
      assert(bytes.subarray(0,11).equals(Buffer.from('RMTPLUGIN1\n')))
      assert(verify(null,bytes.subarray(0,-64),key,bytes.subarray(-64)))
    }
    let files=item.path
    if(item.kind==='workbench'&&item.path.endsWith('-update.zip')){
      const manual=item.path.replace(/-update\.zip$/,'.zip')
      const file=path.join(dir,manual)
      assert(verify(null,readFileSync(file),key,readFileSync(file+'.sig')))
      files+=' '+manual+' '+manual+'.sig'
    }
    const group=item.path.split('/')[0]
    if(!packages.has(group))packages.set(group,[])
    packages.get(group).push({files,hash:item.sha256})
  }
  indexes.push({tag,rel})
}
assert(indexes.length&&packages.size)
if(process.env.RMT_PRIVATE_DRAFT){
  console.log('Verified private draft indexes and packages:',indexes.length,packages.size)
  process.exit(0)
}
console.log('# Run from the output directory only after approval. Verify existing assets by SHA-256 and skip identical versions.')
for(const [tag,assets] of packages)console.log('gh release create '+tag+' '+assets.map(a=>a.files).join(' ')+
  ' --repo '+repo+' --latest=false --generate-notes # '+assets.map(a=>a.hash).join(' '))
console.log('# Create missing channel tags first. Replace the index only after checking all package downloads.')
for(const {tag,rel} of indexes){
  console.log('# gh release create '+tag+' --repo '+repo+' --latest=false --notes "Signed channel index"')
  console.log('gh release upload '+tag+' '+rel+' --repo '+repo+' --clobber')
}
