// 仅解包本地 x64 测试归档，不启动桌面。升级预期取自 ZIP 内的发行清单和插件版本。
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {compareVersions} from '../../tools/check-release-versions.mjs'
import {upgradeRange} from '../../tools/release/release-variants.mjs'
import {createMacroStore,fixtureData,macroFile} from '../helpers/plugin-data.mjs'

export const macroPackages=['rmt-macro','rmt-macro-service']
export const managedPackages=[...macroPackages,'rmt-island','rmt-task-center']
const read=file=>JSON.parse(readFileSync(file))
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const tar=(...args)=>execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),args,{windowsHide:true})

export function unpackTestArchive(input,root,previous){
  const meta=read(path.join(input,'rmt-version.json'))
  const {version,distribution}=meta
  assert.equal(meta.test,true,'仅接受测试发行包')
  assert.equal(meta.arch,'x64','需要 Windows x64 测试包')
  assert.match(version,/^\d+\.\d+\.\d+$/)
  const range=upgradeRange(version)
  if(previous)assert.ok(compareVersions(version,previous.version)>0,'目标宿主版本必须高于旧版本')
  assert.equal(distribution?.schema,1,'两个测试包均须带文件归属清单')
  assert.match(distribution.shell||'',/^[a-zA-Z0-9_-]+$/,'此场景需要含工作台外壳的完整发行')
  assert.ok(Array.isArray(distribution.files),'缺少发行文件清单')
  const zip=path.join(input,'rmt-workbench-'+version+'-windows-x64.zip')
  mkdirSync(root)
  tar('-xf',zip,'-C',root)
  const exe=path.join(root,'rmt-workbench.exe'),updater=path.join(root,'rmt-updater.exe')
  assert.deepEqual(read(path.join(root,'rmt-version.json')),meta,'外部版本信息与归档不一致')
  for(const file of [exe,updater]){
    const bytes=readFileSync(file)
    assert.ok(bytes.includes('RMT-DISTRIBUTION-TEST-V1'),'仅接受测试程序 '+file)
    assert.ok(bytes.includes('RMT-ARCHITECTURE-REVIEW-V1'),'两个测试包均须使用 architecture-e2e 调试构建 '+file)
  }
  const {shell,files}=distribution
  const versions={}
  for(const name of [shell,...managedPackages]){
    const service=name==='rmt-macro-service'
    const relative='plugins/'+name+(service?'/plugin.json':'.zip')
    const entry=files.find(f=>f.path===relative)
    assert.equal(entry?.owner,'plugin/'+name,'完整发行缺少对应插件或归属不符 '+relative)
    const file=path.join(root,relative)
    assert.equal(digest(file),entry.sha256,relative)
    const manifest=service?read(file):JSON.parse(tar('-xOf',file,'plugin.json'))
    assert.equal(manifest.name,name,relative)
    assert.match(manifest.version,/^\d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.-]+)?$/,'插件版本无效 '+name)
    versions[name]=manifest.version
  }
  return {root,exe,zip,version,meta,shell,versions,range}
}

export function upgradePair(before,after,{online=false}={}){
  assert.ok(before&&after,'请提供新旧两个测试包目录')
  const base=mkdtempSync(path.join(os.tmpdir(),'rmt-upgrade-'))
  const cleanup=()=>rmSync(base,{recursive:true,force:true,maxRetries:10,retryDelay:350})
  try{
    const previous=unpackTestArchive(before,path.join(base,'previous'))
    const candidate=unpackTestArchive(after,path.join(base,'candidate'),previous)
    if(online){
      const {shell,versions}=candidate
      const standalone=path.join(after,'plugins',shell+'-'+versions[shell]+'-windows-x64.zip')
      assert.equal(digest(standalone),digest(path.join(candidate.root,'plugins',shell+'.zip')),'独立外壳与整包内容不同')
    }
    return {base,previous,candidate,cleanup}
  }catch(error){
    cleanup()
    throw error
  }
}

// 只在一次性资料中预置宏库。每次都重新查找归属目录，避免仅看原件而漏掉实例被替换。
export function seedUpgradeLibrary(home){
  mkdirSync(createMacroStore(home),{recursive:true})
  const library=macroFile(home,'library.json')
  writeFileSync(library,JSON.stringify({version:1,items:[
    {kind:'macro',name:'升级保留',id:'hold',parent:null,steps:[{id:'ret',kind:'return',value:1}]}
  ]}),{flag:'wx'})
  const receipt=path.join(fixtureData(home,'rmt-macro-service','service'),'receipt.json')
  const contents=digest(library),instance=digest(receipt)
  return function checkStore(){
    assert.equal(macroFile(home,'library.json'),library,'升级更换了宏服务资料归属')
    assert.equal(digest(receipt),instance,'升级更换了宏服务存储实例')
    assert.equal(digest(library),contents,'升级改写了宏库')
  }
}

// 未换版的现有安装应保留原来的启用决定。只有首次安装或确有新版时才等待确认。
export function plannedUpdates(target,installed,names=managedPackages){
  return names.filter(name=>{
    const old=installed.find(p=>p.name===name)
    if(!old)return true
    assert.equal(old.enabled,true,'旧包未能启用预期的默认插件 '+name)
    const order=compareVersions(target.versions[name],old.version)
    assert.ok(order>=0,'此场景不支持默认插件降级 '+name)
    return order>0
  })
}
