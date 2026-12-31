import {mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {create,templates} from '../packs/plugin-studio/templates.js'
import {zipFiles} from './plugin-kit/zip.mjs'

const root=fileURLToPath(new URL('../',import.meta.url))
const dir=mkdtempSync(path.join(tmpdir(),'rmt-kit-'))
const entries=[]
function add(file,data){
  mkdirSync(path.dirname(path.join(dir,file)),{recursive:true})
  writeFileSync(path.join(dir,file),data,{flag:'wx'})
  entries.push(file)
}
const read=file=>readFileSync(path.join(root,file))
try{
  for(const file of ['rmt.mjs','check.mjs','link.mjs','zip.mjs','plugin.d.ts','README.md'])
    add(file,read('tools/plugin-kit/'+file))
  add('LICENSE',read('LICENSE'))
  for(const name of ['templates','inspect'])add(name+'.mjs',read('packs/plugin-studio/'+name+'.js'))
  for(const [kind,title,,id] of templates)
    for(const [file,data] of Object.entries(create(kind,id,title)))add('examples/'+kind+'/'+file,data)
  add('examples/LICENSE',read('packs/examples/LICENSE'))
  for(const file of ['plugin.json','mcp.json','server.mjs'])
    add('examples/task-demo/'+file,read('packs/examples/task-demo/'+file))
  for(const file of ['plugin.mjs','tasks.mjs'])add('examples/task-demo/'+file,read('sdk/'+file))
  mkdirSync(path.join(root,'dist'),{recursive:true})
  const trial=process.argv[2]==='--trial'
  if(trial){
    add('trial.exe',readFileSync(process.argv[3]))
    add('trial.sha256',process.argv[4])
  }
  const output=path.join(root,'dist',trial?'rmt-plugin-kit-1.1.0-windows.zip':'rmt-plugin-kit-1.0.0.zip')
  zipFiles(dir,output,entries)
  console.log(output)
}finally{
  rmSync(dir,{recursive:true,force:true})
}
