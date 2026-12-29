// No builds, tests, git history or network are needed to check a source tree.
import {createHash} from 'node:crypto'
import {readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {parseArgs} from 'node:util'
import {releaseSources} from './release-sources.mjs'

const ledger=new URL('./release-baseline.json',import.meta.url)
const host='rmt-workbench'

// Compare SemVer precedence, ignoring build metadata just as the installer
// does. Prerelease numeric components are compared without rounding.
function parts(version){
  const match=/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.exec(version)
  if(!match)throw Error('无效的版本号 '+version)
  const pre=match[4]?.split('.')
  if(pre?.some(n=>/^0\d+$/.test(n)))throw Error('预发布数字不能带前导零 '+version)
  return {core:match.slice(1,4).map(BigInt),pre}
}
export function compareVersions(left,right){
  const a=parts(left),b=parts(right)
  for(let i=0;i<3;i++)if(a.core[i]!==b.core[i])return a.core[i]>b.core[i]?1:-1
  if(!a.pre||!b.pre)return Number(!!b.pre)-Number(!!a.pre)
  for(let i=0;i<Math.min(a.pre.length,b.pre.length);i++){
    const x=a.pre[i],y=b.pre[i]
    if(x===y)continue
    const nx=/^\d+$/.test(x),ny=/^\d+$/.test(y)
    if(nx!==ny)return nx?-1:1
    return (nx?BigInt(x)>BigInt(y):x>y)?1:-1
  }
  return Math.sign(a.pre.length-b.pre.length)
}

// Remember the actual collection in the most recent full archive independently
// of later, standalone plugin releases. A plugin-only publication cannot
// silently change the contents of an existing host archive.
export function bundleFingerprint(packages){
  const items=[...packages].filter(([name,item])=>item.bundled&&name!==host)
    .map(([name,{version,sha256}])=>[name,version,sha256]).sort(([a],[b])=>a<b?-1:a>b?1:0)
  return createHash('sha256').update(JSON.stringify(items)).digest('hex')
}

export function compareRelease(current,baseline,{only,bundle=false,previousBundle}={}){
  const errors=[],changed=[]
  if(only&&!current.has(only))throw Error('未登记的交付包 '+only)
  for(const [name,item] of current){
    if(only&&only!==name||bundle&&!item.bundled)continue
    parts(item.version)
    const old=baseline[name]
    if(!old){
      changed.push(name)
      continue
    }
    if(!/^[a-f0-9]{64}$/.test(old.sha256))throw Error(name+' 的版本基线无效')
    const order=compareVersions(item.version,old.version)
    if(order<0)errors.push(name+' 版本回退 '+old.version+' → '+item.version)
    if(order===0&&item.sha256!==old.sha256)
      errors.push(name+' 的交付内容已变更，请将 '+old.version+' 升至更高版本')
    if(order>0)changed.push(name)
  }
  if(bundle&&!changed.includes(host)&&bundleFingerprint(current)!==previousBundle)
    errors.push('整包包含更新的预装组件，请同时提升宿主版本。单独发布插件时请使用 --only 包名。')
  if(errors.length)throw Error(errors.join('\n')+'\n详见 docs/版本交付.md 的版本方案')
  return changed
}

export function checkRelease(options={}){
  const baseline=JSON.parse(readFileSync(ledger,'utf8'))
  if(baseline.schema!==1||!baseline.packages?.[host]||!/^[a-f0-9]{64}$/.test(baseline.bundle))throw Error('缺少有效的版本基线')
  const current=releaseSources()
  const changes=compareRelease(current,baseline.packages,{...options,previousBundle:baseline.bundle})
  return {current,changes,baseline}
}

if(process.argv[1]&&path.resolve(process.argv[1])===fileURLToPath(import.meta.url)){
  const {values}=parseArgs({options:{only:{type:'string'},bundle:{type:'boolean'},record:{type:'boolean'}}})
  if(values.bundle&&values.only!==undefined||values.only==='')throw Error('请选择 --bundle 或 --only 包名')
  if(values.record&&values.only===host)throw Error('记录宿主版本时必须使用 --bundle')
  if(values.record&&!values.bundle&&!values.only)throw Error('记录已交付内容时必须明确指定 --bundle 或 --only 包名')
  const {current,changes,baseline}=checkRelease(values)
  for(const name of changes){
    const {version,sha256}=current.get(name)
    console.log(name+'  '+(baseline.packages[name]?.version??'新增')+' → '+version)
    if(values.record)baseline.packages[name]={version,sha256}
  }
  if(values.record&&values.bundle)baseline.bundle=bundleFingerprint(current)
  if(values.record&&changes.length)writeFileSync(ledger,JSON.stringify(baseline,null,2)+'\n')
  console.log(values.record?'已记录交付基线，请复核差异':'版本检查通过，范围为 '+(values.only??(values.bundle?'宿主和预装组件':current.size+' 个交付包')))
}
