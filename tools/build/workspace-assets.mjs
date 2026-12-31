// SPDX-License-Identifier: MPL-2.0
// This build-time library is optional. Each package declares exactly the
// files it consumes. Both adapters import the same modules without rewriting
// their source. Installed packages always include their own copies.
import {lstatSync,readFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=fileURLToPath(new URL('../../ui/kit/',import.meta.url))
const file=name=>path.join(root,name)
const text=name=>readFileSync(file(name),'utf8').replaceAll('\r\n','\n')

export function uiModules({frontend,workbench}){
  const modules=(workbench??frontend).modules??[]
  const pattern=workbench?/^(?:[-\w]+\/)*[-\w]+\.(?:m?js|css)$/:/^[-A-Za-z0-9_]{1,80}\.js$/
  if(!Array.isArray(modules)||modules.some(f=>typeof f!=='string'||!pattern.test(f)))
    throw new Error('Invalid UI plugin modules')
  return modules
}

export function workspaceAssets(cwd,entry){
  const assets=new Map()
  if(path.basename(cwd)==='plugin-agent'){
    for(const name of ['templates.js','inspect.js']){
      if(entry.modules?.includes(name))assets.set(name,readFileSync(path.join(cwd,'../plugin-studio',name)))
    }
  }
  const {theme,setup}=entry.workspace??{}
  for(const name of [theme,setup]){
    if(name!==undefined&&(!entry.layout||!entry.modules?.includes(name)))
      throw Error('Undeclared workspace module: '+name)
  }
  const config=path.join(cwd,'ui-build.json')
  const stat=lstatSync(config,{throwIfNoEntry:false})
  if(!stat)return assets
  if(!stat.isFile())throw Error('Invalid UI source configuration')
  const spec=JSON.parse(readFileSync(config,'utf8'))
  const library=JSON.parse(text('library.json'))
  if(spec.library!==library.name)throw Error('Unknown UI library: '+spec.library)
  const {module,layout,styles}=library.theme
  const modules=new Set([...library.shared,...(entry.layout?library.workspace:styles)])
  for(const name of entry.modules??[]){
    if(lstatSync(path.join(cwd,name),{throwIfNoEntry:false}))continue
    if(entry.layout&&name===module){
      const css=styles.map(text).join('\n')
      assets.set(name,Buffer.from('export const html='+JSON.stringify(text(layout))+
        '\nexport const css='+JSON.stringify(css)+'\n'))
    }else if(modules.has(name)){
      assets.set(name,readFileSync(file(name)))
    }
  }
  return assets
}
