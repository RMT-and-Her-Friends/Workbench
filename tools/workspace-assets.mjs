// SPDX-License-Identifier: MPL-2.0
// Optional build-time sources. An installed workspace is self-contained,
// even when a different workbench is selected or the default one is absent.
import {lstatSync,readFileSync} from 'node:fs'
import path from 'node:path'

const source=new URL('../packs/workbench/',import.meta.url)
const read=file=>readFileSync(new URL(file,source),'utf8').replaceAll('\r\n','\n')
const styles=['shell','source-policy','sidebars','widgets','journal']
const parts=['keymap.js','controls.js','source-policy.js','views/sidebars.js','security.js','session-view.js','tools.js']
const files=new Map(parts.map(file=>['workspace-'+path.basename(file),file]))
files.set('workspace-layout.js','workspace-layout.js')
const imports=new Map([...files].map(([name,file])=>[new URL(file,source).href,name]))
const bridge=new Set(['./updates.js','../../sdk/platform/protocol.js','../../sdk/platform/plugin-runtime.js'])

function moduleSource(file,modules){
  // Resolve before flattening so all static imports refer to packaged modules
  // or the same public SDK supplied to any other isolated workspace.
  return read(file).replace(/((?:from|import)\s*["'])(\.\.?\/[-.\w/]+\.js)(["'])/g,(_,prefix,ref,end)=>{
    const local=imports.get(new URL(ref,new URL(file,source)).href)
    if(local&&modules.includes(local))return prefix+'./'+local+end
    if(bridge.has(ref))return prefix+'../../sdk/frame-api.js'+end
    if(ref.startsWith('../../sdk/'))return prefix+ref+end
    throw Error('Unpackaged workspace dependency: '+file+' -> '+ref)
  })
}

export function workspaceAssets(cwd,frontend){
  const generated=new Map()
  const {theme,setup}=frontend.workspace??{}
  for(const name of [theme,setup]){
    if(name!==undefined&&(!frontend.layout||!frontend.modules?.includes(name)))
      throw Error('Undeclared workspace module: '+name)
  }
  if(!frontend.layout)return generated
  for(const name of frontend.modules??[]){
    if(name!=='workspace-theme.js'&&!files.has(name))continue
    // A plugin's own files always take precedence, including when repackaging.
    if(lstatSync(path.join(cwd,name),{throwIfNoEntry:false}))continue
    if(name==='workspace-theme.js'){
      const css=styles.map(part=>read('styles/'+part+'.css')).join('\n')
      generated.set(name,Buffer.from('export const html='+JSON.stringify(read('workspace.html'))+
        '\nexport const css='+JSON.stringify(css)+'\n'))
    }else generated.set(name,Buffer.from(moduleSource(files.get(name),frontend.modules)))
  }
  return generated
}
