import test from 'node:test'
import assert from 'node:assert/strict'
import {pendingUpdates,difference,verifyUpdate,stopTask} from '../../packs/workbench/views/plugin-update.js'

test('启动提醒只包括同来源、兼容且已安装的可更新插件',()=>{
  const update={name:'installed',installed:true,available:true,problem:null}
  assert.deepEqual(pendingUpdates([update,{...update,installed:false},
    {...update,available:false},{...update,problem:'来源不同'},{...update,problem:'不兼容'}]),[update])
})

test('依赖和权限差异保留重复声明次数，忽略无关顺序',()=>{
  const old=['必需服务 echo v1','界面权限 tasks.summary','工具','工具']
  const next=['工具','界面权限 tasks.summary','必需服务 echo v2']
  assert.deepEqual(difference(old,next),['必需服务 echo v2'])
  assert.deepEqual(difference(next,old),['必需服务 echo v1','工具'])
})

test('停用前后复核同一份更新包、原安装修订和文件摘要',()=>{
  const old={name:'meter',enabled:true,installedStamp:'a',installedDigest:'b',sha256:'c'}
  const off={...old,enabled:false}
  verifyUpdate(old,old,true)
  verifyUpdate(old,off,false)
  assert.throws(()=>verifyUpdate(old,old,false))
  assert.throws(()=>verifyUpdate(old,off,true))
  for(const k of ['name','installedStamp','installedDigest','sha256'])
    assert.throws(()=>verifyUpdate(old,{...off,[k]:'changed'},false))
})

test('只停止本次等待中仍在运行的任务，派发未确认时不报告成功',async()=>{
  const wait={phase:'waiting',affected:[{tasks:[{id:'original'}]}]}
  const calls=[]
  const active=[{id:'new',source:'shared',revision:2,runId:'local'}]
  const request=async(method,params)=>{
    calls.push([method,params])
    if(method==='tasks.snapshot')return {active}
    return {dispatched:false}
  }
  assert.equal(await stopTask(request,wait,'new'),false)
  assert.equal(await stopTask(request,{...wait,blocked:true},'original'),false)
  assert.equal(await stopTask(request,{...wait,phase:'closed'},'original'),false)
  assert.equal(calls.length,0)
  assert.equal(await stopTask(request,wait,'original'),false)
  assert.equal(calls.length,1)
  active.push({id:'original',source:'shared',revision:8,runId:'local'})
  assert.equal(await stopTask(request,wait,'original'),false)
  assert.deepEqual(calls.at(-1),['tasks.control',{id:'original',source:'shared',revision:8,action:'stop'}])
})
