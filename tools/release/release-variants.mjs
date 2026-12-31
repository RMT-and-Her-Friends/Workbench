// Schema 1 remains readable by installed single-target updaters. Schema 2
// binds each variant to its own target inside the signed requirements.
import {createHash} from 'node:crypto'
import {compareVersions} from '../check-release-versions.mjs'

const id=/^[a-z][a-z0-9._-]{0,63}$/
// 1.2.0 起更新器按目标清单安装。Cargo 用逗号连接的条件取交集，
// 渠道只能收紧整包升级范围，独立插件始终使用自己的原始声明。
export function upgradeRange(version,restriction){
  const floor='1.2.0'
  if(!version.startsWith('1.')||compareVersions(version,floor)<0)
    throw Error('此目标版本尚无已核对的升级范围 '+version)
  const range='>='+floor+', <2.0.0'
  const extra=restriction?.trim()
  return extra&&extra!=='*'&&extra!==range?range+', '+extra:range
}

export function targetName({os,arch}){
  if(![os,arch].every(s=>typeof s==='string'&&id.test(s)))throw Error('Missing or invalid package target')
  return os+'-'+arch
}
export function distributionVariant(requires,target,variants){
  const platform=requires.platform??{}
  const name=targetName(target)
  if(['os','arch'].some(key=>Object.hasOwn(platform,key)&&platform[key]!==target[key]))
    throw Error('Package target differs from the manifest')
  if(!variants){
    if(name!=='windows-x64')throw Error('Use --variants for a multi-target index')
    return {requires,suffix:name}
  }
  // Portable manifests can be narrowed to a channel's supported target.
  const bound={...requires,platform:{...platform,os:target.os,arch:target.arch}}
  const condition=JSON.stringify([bound.host,[...(bound.capabilities??[])].sort(),bound.runtime?.node,
    [...(platform.desktop??[])].sort()])
  const key=createHash('sha256').update(condition).digest('hex').slice(0,12)
  return {requires:bound,suffix:name+'-'+key}
}
export function validateVariants({schema,platform,items}){
  const variants=schema===2&&platform==='variants'
  if(!variants&&!(schema===1&&platform==='windows-x64'))throw Error('Invalid distribution platform')
  const names=new Map(),paths=new Set(),conditions=new Set()
  for(const item of items){
    if(variants){
      const target=item.requires.platform??{}
      const condition=JSON.stringify([item.name,distributionVariant(item.requires,target,true).suffix])
      if(conditions.has(condition))throw Error('Duplicate variant requirements for '+item.name)
      conditions.add(condition)
    }
    const previous=names.get(item.name)
    if(previous&&(!variants||previous.version!==item.version||previous.origin!==item.origin))
      throw Error('Inconsistent package variants for '+item.name)
    if(paths.has(item.path))throw Error('Duplicate package variant '+item.path)
    names.set(item.name,item)
    paths.add(item.path)
  }
}
