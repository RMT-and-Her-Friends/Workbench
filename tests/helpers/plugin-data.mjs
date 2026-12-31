// Only for disposable profiles with exactly one known installation. Read
// the files the child actually wrote, never resolve a user's data by name.
import {mkdirSync,readdirSync,writeFileSync} from 'node:fs'
import {createHash,randomUUID} from 'node:crypto'
import path from 'node:path'
import assert from 'node:assert/strict'

export function fixtureData(home,name,kind='tools'){
  const bucket=path.join(home,'plugin-data','v1-'+name)
  const owners=readdirSync(bucket,{withFileTypes:true}).filter(e=>e.isDirectory()&&/^[a-f0-9]{64}$/.test(e.name))
  assert.equal(owners.length,1,'expected one data owner for fixture '+name)
  return path.join(bucket,owners[0].name,kind)
}

// 只在全新临时资料中预置已初始化的发行版宏库，不写安装、启用或授权记录。
// 归属按 install/data.rs 计算，实例回执与 service_storage.rs 的 v1 格式一致。
// 桌面启动后通过 macroFile 读取宿主实际选用的目录，不再推算或回退到其他路径。
export function createMacroStore(home){
  const name='rmt-macro-service'
  const digest=value=>createHash('sha256').update(value).digest('hex')
  const owner=digest(JSON.stringify(['plugin-data/v1',name,['release',''],'']))
  const bucket=path.join(home,'plugin-data','v1-'+name)
  const root=path.join(bucket,owner)
  const service=path.join(root,'service')
  const data=path.join(service,'data')
  const publication={schema:1,name,owner,id:digest(randomUUID()),source:{digest:digest(''),entries:0,bytes:0}}
  mkdirSync(path.dirname(bucket),{recursive:true})
  mkdirSync(bucket)
  mkdirSync(data,{recursive:true})
  writeFileSync(path.join(root,'service-storage.json'),JSON.stringify({committed:true,publication}),{flag:'wx'})
  writeFileSync(path.join(service,'receipt.json'),JSON.stringify(publication),{flag:'wx'})
  return path.join(data,'macros')
}

export function macroFile(home,...parts){
  return path.join(fixtureData(home,'rmt-macro-service','service'),'data','macros',...parts)
}
export function macroExchange(home,...parts){
  const owner=path.basename(path.dirname(fixtureData(home,'rmt-macro-service','service')))
  return path.join(home,'plugin-files','v1-rmt-macro-service',owner,...parts)
}
