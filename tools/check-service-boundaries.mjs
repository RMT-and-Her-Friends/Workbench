// Check the whole workspace, including optional and platform-specific paths.
// Dev and build dependencies also force Cargo to open the other manifests.
import {execFileSync} from 'node:child_process'
import {servicePackages} from './service-packages.mjs'
import {readFileSync} from 'node:fs'
const previous=JSON.parse(readFileSync(new URL('../conformance/previous-ai.json',import.meta.url))).services
const services=[...servicePackages,...previous]
import {fileURLToPath} from 'node:url'
import {root} from './test-scope.mjs'

const host='rmt-workbench'
const ui=['tao','wry','webview2-com','webview2-com-sys']
const shared=['rmt-protocol','rmt-service-contract','rmt-runtime','rmt-tool-contract','rmt-tool-executor','rmt-service-sdk']
const rules=new Map([
  [host,[...services,'rmt-conversation-store','rmt-model-client','rmt-tool-executor','rmt-service-sdk','rmt-model-transport','rmt-macro-assistance']],
  ...services.map(name=>[name,[host,
    ...(['rmt-ai-service','rmt-conversation-service'].includes(name)?[]:['rmt-conversation-store']),...services.filter(other=>other!==name),...ui,
    ...(['rmt-agent-service','rmt-conversation-service'].includes(name)?['rmt-model-transport']:[]),
    ...(['rmt-macro-service','rmt-macro-adapter'].includes(name)?['rmt-model-transport']:['rmt-macro-assistance'])]]),
  ...shared.map(name=>[name,[host,...services,...ui,'rmt-model-transport','rmt-macro-assistance']])
])

export function checkBoundaries(packages){
  const graph=new Map(packages.map(p=>[p.name,p.dependencies.map(d=>d.name)]))
  for(const [start,banned] of rules){
    if(!graph.has(start)&&previous.includes(start))continue
    if(!graph.has(start))throw new Error('缺少独立 Cargo 包 '+start)
    const seen=new Set([start]),queue=[[start]]
    for(const route of queue){
      for(const dep of graph.get(route.at(-1))??[]){
        if(banned.includes(dep))throw new Error('跨越服务构建边界 '+[...route,dep].join(' → '))
        if(seen.has(dep)||!graph.has(dep))continue
        seen.add(dep)
        queue.push([...route,dep])
      }
    }
  }
}

if(process.argv[1]===fileURLToPath(import.meta.url)){
  const {packages}=JSON.parse(execFileSync(process.env.CARGO||'cargo',
    ['metadata','--format-version','1','--no-deps','--offline','--locked'],
    {cwd:root,encoding:'utf8',windowsHide:true}))
  checkBoundaries(packages)
  console.log('通过宿主、共享库和原生服务的 Cargo 工作区依赖检查')
}
