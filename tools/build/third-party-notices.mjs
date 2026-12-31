import {execFileSync} from 'node:child_process'
import {readFileSync,readdirSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=fileURLToPath(new URL('../../',import.meta.url))
const read=file=>readFileSync(file,'utf8').replaceAll('\r\n','\n').trim()
// These published crates omit the repository's MIT file. Recheck on upgrade.
const webview=new Map([
  ['webview2-com@0.39.1','edc2caf886175ccaebe86078c9cfe1ae2a187328'],
  ['webview2-com-sys@0.39.1','edc2caf886175ccaebe86078c9cfe1ae2a187328'],
  ['webview2-com-macros@0.8.1','dffa41a8a46d3f5565eefbff2de57d38d399f158']
])

export function noticesFor(arch){
  const target=({x64:'x86_64',x86:'i686',arm64:'aarch64'})[arch]+'-pc-windows-msvc'
  const meta=JSON.parse(execFileSync(process.env.CARGO||'cargo',
    ['metadata','--format-version','1','--locked','--offline','--filter-platform',target],
    {cwd:root,windowsHide:true,maxBuffer:64*1024*1024}))
  const packages=new Map(meta.packages.map(p=>[p.id,p]))
  const graph=new Map(meta.resolve.nodes.map(node=>[node.id,node.deps
    .filter(d=>d.dep_kinds.some(k=>k.kind!=='dev')).map(d=>d.pkg)]))
  const cache=new Map()
  function licenses(p){
    if(cache.has(p.id))return cache.get(p.id)
    const dir=path.dirname(p.manifest_path)
    const key=p.name+'@'+p.version
    const files=readdirSync(dir,{recursive:true,withFileTypes:true})
      .filter(f=>f.isFile()&&/^(licen[cs]e|copying|notice|copyright|third[-_]?partynotices)([._-]|$)/i.test(f.name))
      .map(f=>path.join(f.parentPath,f.name)).sort()
    const texts=files.map(read)
    if(webview.has(key)){
      const rev=JSON.parse(read(path.join(dir,'.cargo_vcs_info.json'))).git.sha1
      if(rev!==webview.get(key))throw Error('Unexpected WebView2 revision')
      texts.push(read(new URL('./webview2-rs-LICENSE.txt',import.meta.url)))
    }
    // selectors references MPL 2.0 in its source headers.
    if(key==='selectors@0.41.0'&&p.license==='MPL-2.0'){
      const css=meta.packages.find(x=>x.name==='cssparser'&&x.license==='MPL-2.0')
      texts.push(read(path.join(path.dirname(css.manifest_path),'LICENSE')))
    }
    if(!p.license||!texts.some(t=>t.length>500)||texts.some(t=>!t||/[\0\uFFFD]/.test(t)))
      throw Error('Review third-party license files for '+key)
    cache.set(p.id,texts)
    return texts
  }
  return names=>{
    const ids=new Set(names.map(name=>{
      const p=meta.packages.find(p=>!p.source&&p.name===name)
      if(!p)throw Error('Unknown package '+name)
      return p.id
    }))
    for(const id of ids)for(const dep of graph.get(id))ids.add(dep)
    const texts=new Map()
    const lines=['## 第三方软件声明 / Third-party notices','',
      '以下声明仅适用于所列第三方组件，包含构建依赖。相同原文按编号合并。不同组件各自适用其许可条款。',
      'Source code, including MPL-2.0 sources, is available from the versioned download links below.',
      'Target: '+target+' | '+names.join(', '),'']
    if(names.includes('rmt-workbench'))lines.push('Microsoft Visual C++ Runtime (vcruntime140*.dll) © Microsoft Corporation.','')
    if(names.includes('rmt-browser-view'))lines.push('Playwright Core: see node_modules/playwright-core/{LICENSE, NOTICE, ThirdPartyNotices.txt}.','')
    for(const id of [...ids].sort()){
      const p=packages.get(id)
      if(!p.source)continue
      if(p.source!=='registry+https://github.com/rust-lang/crates.io-index')throw Error('Check source '+id)
      const refs=new Set(licenses(p).map(t=>{
        if(!texts.has(t))texts.set(t,texts.size+1)
        return texts.get(t)
      }))
      lines.push(p.name+' '+p.version+' | '+p.license+' | ['+[...refs].join(', ')+']',
        'https://crates.io/api/v1/crates/'+p.name+'/'+p.version+'/download','')
    }
    if([...ids].some(id=>packages.get(id).name==='webview2-com-sys'))
      lines.push('Microsoft WebView2 Loader © Microsoft Corporation. https://aka.ms/webview2','')
    for(const [text,n] of texts)lines.push('----- ['+n+'] -----',text,'')
    return lines.join('\n')
  }
}
