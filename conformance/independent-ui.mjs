// The staging CLI runs in a thin checkout, without Rust, host sources,
// another workspace or the default shell. Only the package goes to the app.
import {execFileSync} from 'node:child_process'
import {cpSync,existsSync,mkdirSync,readFileSync,writeFileSync} from 'node:fs'
import assert from 'node:assert/strict'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=fileURLToPath(new URL('../',import.meta.url))
const tools=['stage-plugins.mjs','windows-runtime.mjs','workspace-assets.mjs','check-release-versions.mjs',
  'release-contracts.mjs','contract-diff.mjs','release-sources.mjs','release-impact.json','contract-reference-707ea76.json','release-baseline.json']
export function copySources(dir,folders){
  mkdirSync(dir,{recursive:true})
  const paths=['ui/kit','sdk/service.mjs','packs/frontend.json',...folders.map(name=>'packs/'+name),...tools.map(name=>'tools/'+name)]
  for(const file of paths)cpSync(path.join(root,file),path.join(dir,file),{recursive:true})
  if(folders.includes('chat')){
    const file=path.join(dir,'packs/frontend.json')
    const previous=JSON.parse(readFileSync(path.join(root,'conformance/previous-ai.json'))).frontends
    writeFileSync(file,JSON.stringify({...JSON.parse(readFileSync(file)),'rmt-chat':previous['rmt-chat']}))
  }
}
export function buildWorkspace(temp,id){
  const cwd=path.join(temp,'build-'+id)
  copySources(cwd,[id])
  assert(!existsSync(path.join(cwd,'packs/workbench')))
  const doc=JSON.parse(readFileSync(path.join(cwd,'packs',id,'plugin.json'),'utf8'))
  execFileSync(process.execPath,['tools/stage-plugins.mjs','--ui',id],{windowsHide:true,cwd})
  const zip=path.join(cwd,'dist/plugins',doc.name+'-'+doc.version+'.zip')
  assert.ok(existsSync(zip))
  return zip
}
