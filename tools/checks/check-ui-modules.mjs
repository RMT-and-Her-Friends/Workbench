// Exercise static imports against a single package's actual generated files.
// Only link modules. Dynamic imports, SDK availability at runtime and lifecycle
// calls belong to the isolated desktop tests.
import {existsSync,readFileSync} from 'node:fs'
import {posix as path} from 'node:path'
import {SourceTextModule} from 'node:vm'
import {uiModules,workspaceAssets} from '../build/workspace-assets.mjs'

function firstCycle(edges){
  const done=new Set(),stack=new Set()
  function visit(id){
    if(stack.has(id))return [...stack].slice([...stack].indexOf(id)).concat(id)
    if(done.has(id))return
    stack.add(id)
    for(const target of edges.get(id)){
      const cycle=visit(target)
      if(cycle)return cycle
    }
    stack.delete(id)
    done.add(id)
  }
  for(const id of edges.keys()){
    const cycle=visit(id)
    if(cycle)return cycle
  }
}

async function link(dir,ext){
  const {workbench,frontend}=ext
  const prefix=workbench?'/ui/':'/packs/plugin/'
  const files=uiModules(ext).filter(file=>/\.m?js$/.test(file))
  if(frontend)files.push('main.js')
  const generated=workspaceAssets(dir,workbench??frontend)
  const modules=new Map(),edges=new Map()
  function add(id,source){
    if(modules.has(id))throw Error('重复模块 '+id)
    modules.set(id,new SourceTextModule(source,{identifier:id}))
    edges.set(id,new Set())
  }
  for(const file of files){
    add(prefix+file,generated.get(file)?.toString('utf8')??readFileSync(path.join(dir,file),'utf8'))
  }
  function resolve(specifier,{identifier:from}){
    if(!/^(?:\.{1,2}\/|\/)/.test(specifier))throw Error(from+' 不支持导入 '+specifier)
    const id=path.resolve(path.dirname(from),specifier)
    if(!modules.has(id)&&(workbench||frontend.layout)&&/^\/sdk\/(?:platform\/)?[-\w]+\.js$/.test(id))
      add(id,readFileSync(id.slice(1),'utf8'))
    if(!modules.has(id))throw Error(from+' 引用了包外或未声明的模块 '+specifier)
    edges.get(from).add(id)
    return modules.get(id)
  }
  for(const module of modules.values())if(module.status==='unlinked')await module.link(resolve)
  // ES modules can legitimately be cyclic. Report the actual route for review.
  const cycle=firstCycle(edges)
  if(cycle)console.warn(dir+' 静态导入环 '+cycle.join(' → '))
}

export async function checkInterfaces(scripts){
  const dirs=new Set(scripts.map(file=>file.match(/^(packs\/(?:examples\/)?[-\w]+)\//)?.[1]).filter(Boolean))
  let checked=0
  for(const dir of dirs){
    const manifest=path.join(dir,'plugin.json')
    if(!existsSync(manifest))continue
    const ext=JSON.parse(readFileSync(manifest,'utf8')).extensions?.['local.rmt.workbench']
    if(!ext?.workbench&&!ext?.frontend)continue
    try{
      await link(dir,ext)
      checked++
    }catch(error){
      throw Error(dir+' 静态导入检查失败，'+error.message,{cause:error})
    }
  }
  if(checked)console.log('通过 '+checked+' 个界面包的静态模块链接检查')
}
