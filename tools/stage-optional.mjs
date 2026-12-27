// Optional plugins are distributed separately. Never add these to the host's
// built-in trust list or install them into a user's data directory.
import {copyFileSync,lstatSync,readFileSync,readdirSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {directory,destination,stageNative} from './stage-plugins.mjs'

const root=fileURLToPath(new URL('../',import.meta.url))
const read=file=>JSON.parse(readFileSync(file,'utf8'))

function copy(from,to,name){
  const src=path.join(from,name),stat=lstatSync(src)
  if(stat.isDirectory()){
    const dir=directory(to,name)
    const children=new Set(readdirSync(src))
    for(const child of readdirSync(dir)){
      if(!children.has(child))throw new Error('Unexpected existing file in staged dependency: '+path.join(dir,child))
    }
    for(const child of children)copy(src,dir,child)
  }else if(stat.isFile())copyFileSync(src,destination(to,name))
  else throw new Error('Unexpected link in package: '+src)
}

export function stageOptional(profile,readerOnly=false){
  const natives=[{name:'rmt-reader',displayName:'AI 轻浏览器'}]
  if(!readerOnly)natives.push({name:'rmt-spreadsheet',displayName:'表格读写'})
  const {output,packs}=stageNative(profile,'optional-plugins',natives)
  for(const pack of packs){
    copy(path.join(root,'packs',pack.name.slice(4)),pack.dir,'README.md')
    pack.files.push('README.md')
  }
  if(readerOnly)return {output,packs}
  const source=path.join(root,'optional','browser')
  const {name,version}=read(path.join(source,'plugin.json'))
  const expected=read(path.join(source,'package-lock.json')).packages['node_modules/playwright-core'].version
  const modules=path.join(source,'node_modules')
  if(name!=='rmt-browser'||!lstatSync(modules).isDirectory()||
     read(path.join(modules,'playwright-core','package.json')).version!==expected)
    throw new Error('Unexpected browser plugin or dependency. Run npm run build:optional.')
  const dir=directory(path.dirname(packs[0].dir),name)
  const files=['plugin.json','mcp.json','package.json','package-lock.json','browser.mjs','server.mjs','runtime.mjs','moli.mjs','records.mjs','view.mjs','records.test.mjs','test.mjs','runtime.test.mjs','README.md']
  for(const file of files)copy(source,dir,file)
  if(process.platform==='win32'){
    copy(output,directory(dir,'bin'),'rmt-browser-view.exe')
    files.push('bin/rmt-browser-view.exe')
  }
  copy(modules,directory(dir,'node_modules'),'playwright-core')
  files.push('node_modules/playwright-core')
  packs.push({name,version,dir,files})
  console.log('Optional plugins: '+packs.map(p=>path.relative(root,p.dir)).join(', '))
  return {output,packs}
}

if(process.argv[1]&&path.relative(process.argv[1],fileURLToPath(import.meta.url))==='')
  stageOptional(process.argv.includes('--release')?'release':'debug',process.argv.includes('--reader'))
