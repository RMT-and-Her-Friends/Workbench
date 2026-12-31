// Default checks the intended behavior. --baseline requires both original defects.
import assert from 'node:assert/strict'
import { setValue, until } from '../helpers/windows.mjs'
import { isolated, macro, role, row, el } from '../helpers/reference-window.mjs'

const baseline = process.argv.includes('--baseline')

async function restore() {
  const writer = macro('writer', '更新总额', [{ kind: 'variable', id: 'total', scope: 'shared', op: 'set', name: '总额', value: 100 }])
  const reader = macro('reader', '定时汇报', [{ kind: 'return', id: 'output', value: { $var: '共享.总额' } }])
  reader.triggers = [{ id: 'timer', kind: 'interval', seconds: baseline ? 86400 : 2, enabled: true }]
  return isolated([writer, reader], async ({ main, ui, wait, click, select, run, book, disk, restart, shot }) => {
    const shared = params => ui(`import('./protocol.js').then(({request}) => request('macro.shared', ${JSON.stringify(params)}))`)
    await select('writer')
    await shared({ op: 'set', name: '总额', value: 80 })
    await click(role('macro-vars-tab'))
    await click(role('variable-rename') + '[data-path="共享.总额"]')
    await setValue(main, role('variable-new-name'), '报销总额')
    await click(role('variable-rename-save'))
    await until('rename both references', async () => {
      const saved = await book()
      return saved.writer.steps[0].name === '报销总额' && saved.reader.steps[0].value.$var === '共享.报销总额'
    })
    assert.deepEqual((await shared({ op: 'list' })).variables, { 报销总额: '80' })
    assert.equal(await run('reader'), 80)
    await select('writer')
    await click(role('macro-versions'))
    await click(role('macro-version') + '[data-reason=bulk]')
    await click(role('macro-rollback-item') + '[data-item=writer]')
    if (!baseline) {
      await wait(el(role('macro-restore-ok')) + '?.getClientRects().length')
      const preview = await ui(el('#action p') + '.textContent')
      assert.match(preview, /报销总额/)
      assert.match(preview, /定时汇报/)
      await shot('restore-impact')
    }
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("已恢复")')
    const saved = await book()
    assert.equal(saved.reader.steps[0].value.$var, '共享.报销总额')
    assert.equal(saved.reader.triggers.find(t => t.id === 'timer')?.enabled, true)
    await run('writer')
    const variables = (await shared({ op: 'list' })).variables
    const value = await run('reader')
    assert.deepEqual({ name: saved.writer.steps[0].name, variables, value }, baseline
      ? { name: '总额', variables: { 总额: '100', 报销总额: '80' }, value: 80 }
      : { name: '报销总额', variables: { 报销总额: '100' }, value: 100 })
    if (!baseline) {
      const raw = await disk()
      assert.equal(raw.version, 2)
      const id = raw.bindings.shared.报销总额
      assert.ok(id && !raw.bindings.shared.总额)
      for (const owner of ['writer','reader']) assert.ok(raw.bindings.uses[owner].some(site => site.shared === id))
      await ui('window.timed = []')
      const tick = await wait('window.timed[0]')
      assert.equal(tick.returnValue, '100', JSON.stringify(tick))
      await restart()
      await run('writer')
      assert.equal(await run('reader'), 100)
      assert.equal((await disk()).bindings.shared.报销总额, id)
    }
    return 'writer=100 reader=' + value + (baseline ? '' : ' timer=100 restart=100')
  })
}

async function paste() {
  const action = macro('transform', '选择源', [{ kind: 'return', id: 'ret', value: { $var: '参数.源' } }])
  action.action = { enabled: true, inputs: ['源', '目标'].map(name => ({ name, type: 'text', required: true })) }
  const original = { 源: '甲', 目标: '乙' }
  const renamed = { 源: '乙', 目标: '甲' }
  const caller = macro('caller', '原调用方', [
    { kind: 'call', id: 'invoke', macroId: action.id, args: original, saveAs: '结果' },
    { kind: 'return', id: 'last', value: { $var: '结果' } },
  ])
  return isolated([action, caller, macro('copy', '粘贴副本', [])], async ({ ui, wait, click, select, ctrl, run, book, disk, restart }) => {
    await select('caller')
    await ctrl('a')
    await ctrl('c')
    await select('transform')
    await click(row('transform') + ' + ' + role('macro-menu'))
    await click(role('macro-action'))
    await wait('document.querySelectorAll("[data-role=action-name]").length === 2')
    await ui(`document.querySelectorAll('[data-role=action-name]').forEach((input, i) => {
      input.value = ['目标', '源'][i]
      input.dispatchEvent(new Event('input', { bubbles: true }))
    })`)
    await click(role('action-save'))
    await wait('!document.querySelector("#macro-action")')
    await select('copy')
    await ctrl('v')
    await until('persist both pasted steps', async () => (await book()).copy.steps.length === 2)
    const saved = await book()
    assert.deepEqual(saved.transform.action.inputs.map(input => input.name), ['目标', '源'])
    assert.equal(saved.transform.steps[0].value.$var, '参数.目标')
    assert.deepEqual(saved.caller.steps[0].args, renamed)
    assert.equal(saved.copy.steps[0].macroId, action.id)
    assert.equal(new Set([...saved.caller.steps, ...saved.copy.steps].map(step => step.id)).size, 4)
    const source = await run('caller')
    const copy = await run('copy')
    assert.equal(source, '甲')
    assert.deepEqual({ args: saved.copy.steps[0].args, copy }, baseline
      ? { args: original, copy: '乙' }
      : { args: renamed, copy: source })
    if (!baseline) {
      const raw = await disk()
      const [a, b] = saved.transform.action.inputs.map(p => p.id)
      assert.ok(a && b && a !== b)
      for (const owner of ['caller','copy'])
        assert.deepEqual(raw.bindings.uses[owner].find(site => site.target === action.id).inputs, { 目标:a, 源:b })
      await restart()
      assert.equal(await run('copy'), '甲')
      assert.deepEqual((await book()).transform.action.inputs, saved.transform.action.inputs)
    }
    return 'caller=' + source + ' copy=' + copy + (baseline ? '' : ' restart=甲')
  })
}

async function unknownHistory() {
  const write = (name,value) => macro('a','写入',[{id:'w',kind:'variable',scope:'shared',name,op:'set',value}])
  const read = macro('b','读取',[{id:'r',kind:'return',value:{$var:'共享.报销'}}])
  return isolated([write('总额',9),read], async ({click,wait,ui,disk,run,shot})=>{
    await click(role('macro-versions'))
    await click(role('macro-version')+'[data-reason=bulk]')
    await click(role('macro-rollback-item')+'[data-item=a]')
    const field=el(role('restore-binding'))
    await wait(field+'?.getClientRects().length')
    assert.equal(await ui(field+'.value'),'')
    assert.equal((await disk()).version,1)
    await shot('restore-binding')
    await ui(`(() => {const el=${field};el.value=[...el.options].find(o=>o.text.includes('报销')).value})()`)
    await click(role('restore-resolve'))
    await click(role('macro-restore-ok'))
    await wait('document.querySelector(".toast")?.textContent.includes("已恢复")')
    assert.equal((await disk()).items[0].steps[0].name,'报销')
    await run('a')
    assert.equal(await run('b'),100)
    return 'legacy names require an explicit choice, selected reader=100'
  },[write('总额',100)])
}

async function replacedInput() {
  const action=macro('origin','测试动作',[{kind:'return',id:'r',value:42}])
  action.action={enabled:true,inputs:[{name:'来源',type:'text'}]}
  const caller=macro('caller','调用',[{kind:'call',id:'s',macroId:'origin',args:{来源:'甲'}}])
  return isolated([action,caller,macro('copy','副本',[])],async({main,ui,wait,click,select,ctrl,book,disk,shot})=>{
    await select('caller')
    await ctrl('a')
    await ctrl('x')
    await until('save cut',async()=>(await book()).caller.steps.length===0)
    const old=(await book()).origin.action.inputs[0].id
    await select('origin')
    await click(row('origin')+' + '+role('macro-menu'))
    await click(role('macro-action'))
    await click(role('action-remove-input'))
    await click(role('action-add-input'))
    await setValue(main,role('action-name'),'来源')
    await click(role('action-save'))
    await wait('!document.querySelector("#macro-action")')
    const next=(await book()).origin.action.inputs[0].id
    assert.ok(old && next && next!==old)
    await select('copy')
    await ctrl('v')
    await click(role('paste-cancel'))
    assert.deepEqual((await book()).copy.steps,[])
    await select('copy')
    await ctrl('v')
    await wait(el(role('paste-binding'))+'?.getClientRects().length')
    assert.equal(await ui(el(role('paste-binding'))+'.value'),'')
    await shot('paste-binding')
    await setValue(main,role('paste-binding'),'来源','change')
    await click(role('paste-confirm'))
    await until('rebound cut',async()=>(await book()).copy.steps.length===1)
    assert.deepEqual((await book()).copy.steps[0].args,{来源:'甲'})
    assert.equal((await disk()).bindings.uses.copy[0].inputs.来源,next)
    return 'cut survives cancel, same-name replacement requires rebinding'
  })
}

async function migration() {
  const target=macro('target','读取参数',[{kind:'return',id:'r',value:{$var:'参数.数量'}}])
  target.action={enabled:true,inputs:[{name:'数量',type:'number',default:3}],presets:[{name:'五',args:{数量:5}}]}
  target.triggers=[{id:'scheduled',enabled:false,kind:'interval',seconds:60,args:{数量:7}}]
  const main=macro('main','未改名的调用',[
    {kind:'variable',id:'set',op:'set',scope:'shared',name:'件数',value:12},
    {kind:'call',id:'invoke',macroId:'target',args:{数量:{$var:'共享.件数'}},saveAs:'结果'},
    {kind:'return',id:'read',value:{$var:'结果'}},
  ])
  return isolated([main,target],async({ui,disk,run,restart})=>{
    const original=await disk()
    assert.equal(await run('main'),12)
    assert.deepEqual(await disk(),original)
    const report=await ui(`import('./protocol.js').then(async({request})=>{
      const {library,revision}=await request('macro.open')
      const blocked=await request('macro.put',{library,revision}).then(()=>false,e=>e.detail)
      const params={library,revision,referenceVersion:2,operationId:crypto.randomUUID()}
      const result=await request('macro.put',params)
      const receipt=await request('macro.writeStatus',{operationId:params.operationId})
      const stale=await request('macro.put',{library,revision,referenceVersion:2}).then(()=>false,e=>e.code)
      return {blocked,stale,ack:receipt.state==='committed'&&receipt.value.revision===result.revision}
    })`)
    assert.match(report.blocked,/不支持宏引用/)
    assert.equal(report.stale,'macroConflict')
    assert.equal(report.ack,true)
    const upgraded=await disk()
    assert.equal(upgraded.version,2)
    assert.ok(upgraded.items[1].action.inputs[0].id)
    delete upgraded.items[1].action.inputs[0].id
    assert.ok(upgraded.items[1].action.presets[0].id)
    delete upgraded.items[1].action.presets[0].id
    assert.deepEqual(upgraded.items,original.items)
    await restart()
    assert.equal(await run('main'),12)
    return 'v1=12 v2=12 preset and trigger unchanged, old UI and stale writes rejected, receipt verified'
  })
}

const cases=[['01', restore], ['02', paste]]
if(!baseline)cases.push(['01b',unknownHistory],['02b',replacedInput],['migration',migration])
for (const [id, test] of cases) {
  try {
    const result = await test()
    console.log(baseline ? 'KNOWN' : 'PASS', id, result)
  } catch (error) {
    console.error('FAIL', id, error)
    process.exitCode = 1
  }
}
