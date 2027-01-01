import {mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import {tmpdir} from 'node:os'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {create,templates} from '../packs/plugin-studio/templates.js'
import {compareActions} from './plugin-kit/actions.mjs'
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
  for(const file of ['rmt.mjs','agent.mjs','actions.mjs','SKILL.md','check.mjs','contracts.mjs','link.mjs','zip.mjs','plugin.d.ts','README.md'])
    add(file,read('tools/plugin-kit/'+file))
  add('LICENSE',read('LICENSE'))
  for(const name of ['templates','inspect'])add(name+'.mjs',read('packs/plugin-studio/'+name+'.js'))
  for(const [kind,title,,id] of templates)
    for(const [file,data] of Object.entries(create(kind,id,title)))add('examples/'+kind+'/'+file,data)
  const projects={
    typed:['package.json','package-lock.json','tsconfig.json','build.mjs','plugin.json','ui/layout.html',
      'services/books.ts','assets/books.json','src/main.ts','tests/package.mjs'],
    custom:['plugin.json','style.css','layout.html','main.js'],
    tool:['plugin.json','mcp.json','main.mjs','rmt-tool.mjs']
  }
  for(const [name,files] of Object.entries(projects))
    for(const file of files)add('examples/'+name+'/'+file,read('tools/plugin-kit/'+name+'/'+file))
  for(const file of ['components.ts','components.css']){
    projects.typed.push('ui/'+file)
    add('examples/typed/ui/'+file,read('ui/kit/'+file))
  }
  projects.typed.push('plugin.d.ts')
  add('examples/typed/plugin.d.ts',read('tools/plugin-kit/plugin.d.ts'))
  for(const file of ['plugin.mjs','tasks.mjs','LICENSE']){
    projects.tool.push(file)
    add('examples/tool/'+file,read(file==='LICENSE'?file:'sdk/'+file))
  }
  const original=JSON.parse(read('tools/plugin-kit/action/plugin.json'))
  const alternate=JSON.parse(read('tools/plugin-kit/action-alt/plugin.json'))
  const {lines}=compareActions(original,alternate)
  alternate.extensions['local.rmt.workbench'].views={compare:{
    target:'workbench.page',title:'标签动作迁移对照',
    description:'以下为两个示例版本的清单差异。试用只运行紧凑标签，不修改宏。',
    blocks:[...lines.map(text=>({type:'text',text})),{type:'tool',tool:'local/label',title:'单独试用紧凑标签'}]
  }}
  for(const [kind,doc] of [['action',original],['action-alt',alternate]]){
    projects[kind]=projects.tool
    for(const file of projects[kind]){
      const data=file==='plugin.json'?JSON.stringify(doc,null,2)+'\n':
        file==='main.mjs'?read('tools/plugin-kit/'+kind+'/'+file):readFileSync(path.join(dir,'examples/tool',file))
      add('examples/'+kind+'/'+file,data)
    }
  }
  // Build both sides from a single public service contract.
  const example=read('tools/plugin-kit/meter.json')
  add('examples/meter.json',example)
  const {service,version,contract}=JSON.parse(example)
  const {publisher,contractId,operations}=contract
  const serviceProject=(kind,name,displayName,extension,files)=>{
    const manifest={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',
      name,displayName,version:'1.0.0',extensions:{'local.rmt.workbench':extension}}
    projects[kind]=['plugin.json',...files]
    add('examples/'+kind+'/plugin.json',JSON.stringify(manifest,null,2)+'\n')
    for(const file of files){
      const source=file==='LICENSE'?file:file==='service.mjs'?'sdk/service.mjs':'tools/plugin-kit/'+kind+'/'+file
      add('examples/'+kind+'/'+file,read(source))
    }
  }
  serviceProject('service-provider','meter-north','北侧仪表',{
    requires:{capabilities:['services.bindings.v1','services.registration.v1'],runtime:{node:'>=22'}},
    runtimeService:{api:1,script:'server.mjs',provides:{[service]:version},contract}
  },['main.mjs','server.mjs','service.mjs','LICENSE'])
  serviceProject('service-client','meter-left','左侧读数',{
    requires:{capabilities:['services.bindings.v1']},
    frontend:{api:1,views:['titlebar'],permissions:[],requiresServices:{[service]:version},
      serviceContracts:{[service]:{publisher,contractId}},requiredOperations:{[service]:Object.keys(operations)},
      servicePermissions:{[service]:contract.requires}}
  },['main.js'])
  add('projects.mjs','export default '+JSON.stringify(projects))
  add('examples/LICENSE',read('packs/examples/LICENSE'))
  for(const file of ['plugin.json','mcp.json','server.mjs'])
    add('examples/task-demo/'+file,read('packs/examples/task-demo/'+file))
  for(const file of ['plugin.mjs','tasks.mjs'])add('examples/task-demo/'+file,read('sdk/'+file))
  mkdirSync(path.join(root,'dist'),{recursive:true})
  const trial=process.argv[2]==='--trial'
  if(trial){
    add('checkpoint.exe',readFileSync(process.argv[5]))
    add('checkpoint.sha256',process.argv[6])
    add('trial.exe',readFileSync(process.argv[3]))
    add('trial.sha256',process.argv[4])
  }
  const output=path.join(root,'dist',trial?'rmt-plugin-kit-1.7.0-windows.zip':'rmt-plugin-kit-1.7.0.zip')
  zipFiles(dir,output,entries)
  console.log(output)
}finally{
  rmSync(dir,{recursive:true,force:true})
}
