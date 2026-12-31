// Native Windows host and real macro workers. Each case owns a disposable library.
import assert from 'node:assert/strict'
import {readFile, readdir, writeFile} from 'node:fs/promises'
import path from 'node:path'
import {setValue,until} from '../helpers/windows.mjs'
import {isolated,macro,role,row,el} from '../helpers/reference-window.mjs'

const pair = (id='action') => {
  const m=macro(id,'选择来源',[{kind:'return',id:'result',value:{$var:'参数.来源'}}])
  m.action={enabled:true,inputs:['来源','目标'].map(name=>({name,type:'text',required:true})),
    presets:[{name:'示例',args:{来源:'甲',目标:'乙'}}]}
  return m
}

async function swap({click,select,wait,ui}){
  await select('action')
  await click(row('action')+' + '+role('macro-menu'))
  await click(role('macro-action'))
  await wait('document.querySelectorAll("[data-role=action-name]").length === 2')
  await ui(`document.querySelectorAll('[data-role=action-name]').forEach((input,i)=>{
    input.value=['目标','来源'][i]
    input.dispatchEvent(new Event('input',{bubbles:true}))
  })`)
  await click(role('action-save'))
  await wait('!document.querySelector("#macro-action")')
}

async function runs(){
  const item=pair()
  item.triggers=[{kind:'interval',seconds:2,id:'timer',enabled:true,args:{来源:'定时甲',目标:'定时乙'}}]
  await isolated([item],async ctx=>{
    const {main,ui,click,wait,book,disk,restart,shot}=ctx
    await swap(ctx)
    const current=(await book()).action
    const [source,dest]=current.action.inputs
    const preset=current.action.presets[0]
    assert.deepEqual(preset.args,{目标:'甲',来源:'乙'})
    assert.deepEqual(current.triggers[0].args,{目标:'定时甲',来源:'定时乙'})
    const sites=(await disk()).bindings.uses.action
    for(const kind of ['trigger','presetId']){
      const site=sites.find(s=>s.site?.[0]===kind)
      assert.equal(site.site[1],kind==='trigger'?'timer':preset.id)
      assert.deepEqual(site.inputs,{目标:source.id,来源:dest.id})
    }
    await ui('window.referenceDone=null;window.timed=[];true')
    await click(role('macro-debug'))
    assert.equal(await setValue(main,'#macro-run-args '+role('action-preset'),'示例'),'示例')
    assert.equal(await ui(el('#macro-run-args '+role('action-value')+'[data-param="目标"]')+'.value'),'甲')
    await click('#macro-run-args '+role('action-run'))
    await wait('!!document.querySelector("[data-node-id=result][data-debug-paused=true]")')
    await shot('debug-preset')
    await click(role('macro-debug-step'))
    assert.equal(JSON.parse((await wait('window.referenceDone')).returnValue),'甲')
    assert.equal(JSON.parse((await wait('window.timed[0]')).returnValue),'定时甲')
    await restart()
    assert.equal(JSON.parse((await wait('window.timed[0]')).returnValue),'定时甲')
    assert.equal((await book()).action.action.presets[0].id,preset.id)
    console.log('PASS input swap, preset debug=甲, timer=定时甲 before and after restart')
  })
}

async function undo(){
  const call=macro('caller','临时调用',[{kind:'call',id:'call',macroId:'action',args:{来源:'甲',目标:'乙'}}])
  const current=pair(),old=pair()
  old.name='历史动作'
  await isolated([current,call],async({click,select,ctrl,book,wait,ui,shot})=>{
    await select('caller')
    await ctrl('a')
    await ctrl('x')
    await until('cut',async()=>!(await book()).caller.steps.length)
    const canUndo=el(role('macro-undo'))+'.disabled===false'
    await wait(canUndo)
    async function preview(){
      await click(role('macro-versions'))
      await click(role('macro-version')+'[data-reason=bulk]')
      await click(role('macro-rollback-item')+'[data-item=action]')
      await wait(el(role('macro-restore-ok'))+'?.getClientRects().length')
      assert.match(await ui(el('#action p')+'.textContent'),/临时调用.*撤销/)
    }
    await preview()
    await shot('history-impact')
    await click('#action [data-dismiss]')
    assert.equal(await ui(canUndo),true)
    await preview()
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("已恢复")')
    await select('caller')
    assert.equal(await ui(canUndo),false)
    await ctrl('v')
    await click(role('paste-cancel'))
    assert.deepEqual((await book()).caller.steps,[])
    console.log('PASS cancelling restore preserves undo, incompatible restore prunes stale undo, clipboard stays available')
  },[old])
}

async function recovery(){
  const writer=macro('writer','更新',[{kind:'variable',scope:'shared',op:'set',id:'w',name:'总额',value:100}])
  const reader=macro('reader','查看',[{kind:'return',id:'r',value:{$var:'共享.总额'}}])
  await isolated([writer,reader],async({file,main,click,select,wait,ui,book,disk,restart,run})=>{
    const request=(method,params)=>ui(`import('./protocol.js').then(({request})=>request(${JSON.stringify(method)},${JSON.stringify(params)}))`)
    await select('writer')
    await click(role('macro-vars-tab'))
    await click(role('variable-rename')+'[data-path="共享.总额"]')
    await setValue(main,role('variable-new-name'),'报销总额')
    await click(role('variable-rename-save'))
    await until('joint save',async()=>(await book()).writer.steps[0].name==='报销总额')
    const version=(await request('macro.versions')).versions.find(v=>v.reason==='bulk')
    const before=await disk()
    const preview=async()=>{
      await click(role('macro-versions'))
      await click(role('macro-version')+'[data-reason=bulk]')
      await click(role('macro-rollback-item')+'[data-item=writer]')
      await wait(el(role('macro-restore-ok'))+'?.getClientRects().length')
    }
    await preview()
    await request('macro.shared',{op:'set',name:'报销总额',value:80})
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("重新核对恢复范围")')
    assert.deepEqual(await disk(),before)
    assert.equal(await run('reader'),80)
    await select('writer')
    await preview()
    const competing=JSON.stringify(before,null,2)
    await writeFile(file,competing)
    await click(role('macro-restore-ok'))
    await wait(el(role('macro-save'))+'.textContent.includes("处理冲突")')
    assert.equal(await readFile(file,'utf8'),competing)
    await restart()
    await select('writer')
    await preview()
    // The host publishes once, but the workbench misses its first reply.
    await ui(`(()=>{
      const receive=window.rmtReceive
      window.lost=0
      window.rmtReceive=m=>{
        if(m.value?.revision && m.value?.item?.id==='writer'){
          window.lost++
          return receive({...m,error:{code:'writeUnknown'}})
        }
        return receive(m)
      }
    })()`)
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("已恢复")')
    assert.equal(await ui('window.lost'),1)
    const history=await readdir(path.join(path.dirname(file),'versions'))
    assert.ok(history.includes(version.id))
    assert.equal(history.filter(name=>name.includes('-restore-')).length,1)
    await run('writer')
    assert.equal(await run('reader'),100)
    assert.deepEqual(await disk(),before)
    console.log('PASS stale shared version and competing disk revision abort, lost restore reply verified once, reader=100')
  })
}

function boundCaller(){
  return macro('caller','原调用',[{kind:'call',id:'invoke',macroId:'action',args:{来源:'甲',目标:'乙'},saveAs:'结果'},
    {kind:'return',id:'r',value:{$var:'结果'}}])
}

async function missing(){
  await isolated([pair(),boundCaller()],async ctx=>{
    const {click,wait,run,disk,book,restart,select,shot}=ctx
    await swap(ctx)
    assert.equal(await run('caller'),'甲')
    await select('action')
    await click(row('action')+' + '+role('macro-menu'))
    await click(role('macro-delete'))
    await click(role('macro-delete-ok'))
    await until('missing action',async()=>!(await book()).action)
    const deleted=await disk()
    assert.ok(deleted.bindings.missing.action)
    await restart()
    await select('caller')
    await click(role('macro-versions'))
    await click(role('macro-version')+'[data-reason=bulk]')
    await click(role('macro-recover-item')+'[data-item=action]')
    await wait('document.querySelector(".mc-versions")?.textContent.includes("历史参数与删除前不同")')
    await shot('missing-contract')
    assert.deepEqual(await disk(),deleted)
    await click(role('macro-version-back'))
    await click(role('macro-version-back'))
    await click(role('macro-version')+'[data-reason=delete]')
    await click(role('macro-recover-item')+'[data-item=action]')
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("已恢复")')
    assert.equal(await run('caller'),'甲')
    console.log('PASS deleted target after restart rejects incompatible history and restores original caller=甲')
  },[pair()])
}

async function failedBackup(){
  await isolated([pair(),boundCaller()],async({file,select,click,ui,wait,restart,run})=>{
    const raw=await readFile(file,'utf8')
    // No version directory exists yet in this new profile. Fail the
    // pre-migration backup without modifying the actual library file.
    await writeFile(path.join(path.dirname(file),'versions'),'reserved',{flag:'wx'})
    await select('action')
    await click(row('action')+' + '+role('macro-menu'))
    await click(role('macro-action'))
    await ui(`document.querySelectorAll('[data-role=action-name]').forEach((input,i)=>{
      input.value=['目标','来源'][i]
      input.dispatchEvent(new Event('input',{bubbles:true}))
    })`)
    await click(role('action-save'))
    await wait('document.querySelector("#macro-action .mt-error")?.textContent.includes("保存失败")')
    assert.equal(await readFile(file,'utf8'),raw)
    await click('#macro-action '+role('action-cancel'))
    await restart()
    assert.equal(await run('caller'),'甲')
    assert.equal(await readFile(file,'utf8'),raw)
    console.log('PASS backup failure leaves original v1 bytes, caller and definition intact after restart')
  })
}
for(const test of [runs,undo,recovery,failedBackup,missing]){
  try{await test()}catch(error){console.error('FAIL',test.name,error);process.exitCode=1}
}
