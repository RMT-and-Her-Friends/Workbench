import assert from 'node:assert/strict'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {copyFileSync,readdirSync,readFileSync,writeFileSync,existsSync,unlinkSync,rmdirSync} from 'node:fs'
import path from 'node:path'
import {bindTimers} from '../../tools/trial-shell/timers.js'

// Exercise the same handler against a real shell and the installed counter.
// The standalone trial intentionally has no remote debugging port.
export async function verifyTimers(ui,meters,hideIdle=false){
  await ui.eval("import('/sdk/platform/task-runtime.js').then(({taskService})=>{const button=document.createElement('button');("+
    bindTimers.toString()+")(taskService,button);button.click()})")
  for(const n of [2,1,0]){
    await ui.wait(meters+'[0]?.textContent==="进行中 '+n+'"')
    assert.equal(await ui.eval('!!'+meters+'[0].getClientRects().length'),!hideIdle||n!==0)
  }
  console.log('PASS trial timers 2 → 1 → 0')
}

export async function develop({ui,zip,run,trial,evidence,installControl,disable}){
  await ui.wait('!!document.querySelector("button[data-workspace=plugin-agent]")')
  const page=await ui.workspace('plugin-agent')
  await page.wait('!!document.querySelector("#generate")?.onclick')
  const sent=[],created=[]
  const server=createServer(async(req,res)=>{
    let body=''
    for await(const chunk of req)body+=chunk
    sent.push({body,auth:req.headers.authorization})
    if(sent.length===1)return res.writeHead(503).end()
    const plan=sent.length===2?{ask:'是否改变权限？'}:
      {kind:'tasks',format:sent.length===3?'运行中 {count} 项':'进行中 {count}',hideIdle:sent.length===5}
    res.end(JSON.stringify({choices:[{message:{content:JSON.stringify(plan)}}]}))
  })
  server.listen(0,'127.0.0.1')
  await once(server,'listening')
  const fill=(id,value)=>page.eval('(()=>{const el=document.getElementById("'+id+'");el.value='+JSON.stringify(value)+';el.oninput()})()')
  const submit=async()=>{
    await page.eval('document.querySelector("#consent").click();document.querySelector("#generate").click();true')
    await page.wait('!document.querySelector("#form").disabled',{timeout:75000})
    const state=await page.eval('document.querySelector("#status").textContent')
    console.log('Agent',state,sent.length)
    return state
  }
  const click=async id=>{
    await page.eval('document.getElementById("'+id+'").click();true')
    await page.wait('!document.querySelector("#form").disabled',{timeout:75000})
    const text=await page.eval('document.querySelector("#status").textContent')
    console.log(id,text)
    return text
  }
  const open=async dir=>{
    await fill('folder',dir)
    assert.match(await click('open'),/已读取源码/)
  }
  const options=()=>page.eval('Array.from(document.querySelector("#points").options,o=>o.textContent)')
  try{
    await fill('endpoint','http://127.0.0.1:'+server.address().port+'/v1/chat/completions')
    await fill('model','fixture')
    await fill('key','TEST_ONLY')
    await fill('prompt','在标题栏显示运行中几项')
    await page.eval('document.querySelector("#generate").click();true')
    assert.equal(sent.length,0)
    assert.match(await submit(),/503/)
    assert.equal(await page.eval('document.querySelector("#prompt").value'),'在标题栏显示运行中几项')
    assert.match(await submit(),/需要你决定/)
    assert.equal(await page.eval('document.querySelector("#result").textContent'),'')
    let folder
    for(const index of [0,1]){
      if(index)await fill('prompt','改成进行中加数字，去掉单位')
      assert.match(await submit(),/启动两项计时/)
      const report=await page.eval('document.querySelector("#result").textContent')
      const [,dir,file,session]=report.split('\n').map(s=>s.split(' · ')[1])
      assert.ok(session&&(!folder||dir===folder))
      assert.equal(path.dirname(dir),path.join(process.env.LOCALAPPDATA,'RMT-Projects'))
      assert.match(path.basename(dir),/^meter-[a-f0-9]{32}$/)
      if(!folder)created.push(dir)
      folder=dir
      const code=readFileSync(path.join(dir,'main.js'),'utf8')
      assert.ok(code.includes(index?'进行中 {count}':'运行中 {count} 项'))
      assert.ok(!code.includes('TEST_ONLY'))
      assert.equal(path.join(dir,'task-meter-1.0.'+index+'.zip'),file)
      evidence.trials.push({version:'1.0.'+index,session})
      if(index)copyFileSync(file,zip)
    }
    assert.notEqual(evidence.trials[0].session,evidence.trials[1].session)
    assert.equal(sent.length,4)
    assert.ok(sent.every(s=>s.auth==='Bearer TEST_ONLY'&&!/TEST_ONLY|main\.js|plugin\.json/.test(s.body)))
    assert.match(sent.at(-1).body,/运行中 \{count\} 项/)
    await installControl()
    const main=path.join(folder,'main.js')
    const original=readFileSync(main,'utf8')
    const external=original.replace('    button.textContent','    button.hidden = active.length === 0\n    button.textContent')
    writeFileSync(main,external)
    await open(folder)
    assert.equal((await options()).length,2)
    assert.match(await click('compare'),/先保留/)
    assert.equal(await page.eval('document.querySelector("#restore").disabled'),true)
    assert.match(await page.eval('document.querySelector("#diff").textContent'),/button.hidden/)
    assert.match(await click('keep'),/启动两项计时/)
    evidence.points=await options()
    assert.equal(evidence.points.length,3)
    const compare=async index=>{
      await page.eval('document.querySelector("#points").selectedIndex='+index+';true')
      assert.match(await click('compare'),/目标检查点/)
    }
    await compare(1)
    const changed=external+'// local change\n'
    writeFileSync(main,changed)
    assert.match(await click('restore'),/并发修改/)
    assert.equal(readFileSync(main,'utf8'),changed)
    assert.match(await click('keep'),/启动两项计时/)
    await compare(2)
    assert.match(await click('restore'),/启动两项计时/)
    assert.equal(readFileSync(main,'utf8'),original)
    assert.equal(sent.length,4)

    const other=path.join(path.dirname(zip),'external')
    run('--json','init',other,'tasks')
    const externalManifest=path.join(other,'plugin.json')
    const originalManifest='\uFEFF'+readFileSync(externalManifest,'utf8')
    writeFileSync(externalManifest,originalManifest)
    evidence.external=JSON.parse(run('--json','checkpoint',other)).checkpoint
    await open(other)
    await fill('prompt','空闲时隐藏')
    assert.match(await submit(),/启动两项计时/)
    assert.match(readFileSync(path.join(other,'main.js'),'utf8'),/button.hidden = active.length === 0/)
    copyFileSync(path.join(other,'task-meter-1.0.1.zip'),path.join(path.dirname(zip),'hidden.zip'))
    await compare(1)
    assert.match(await click('restore'),/启动两项计时/)
    assert.equal(readFileSync(externalManifest,'utf8'),originalManifest)
    assert.doesNotMatch(readFileSync(path.join(other,'main.js'),'utf8'),/button.hidden/)
    assert.equal(sent.length,5)
    console.log('PASS handoff in both directions, conflict and restore',evidence.points)
    await page.eval('document.querySelector("#stop").click();true')
    await page.wait('document.querySelector("#status").textContent.includes("已结束")',{timeout:25000})
    await disable()
    await ui.wait('!document.querySelector("button[data-workspace=plugin-agent]")')
    const manifest=path.join(folder,'plugin.json')
    const doc=JSON.parse(readFileSync(manifest))
    doc.version='1.0.2'
    doc.displayName='手动接续'
    writeFileSync(manifest,JSON.stringify(doc))
    const manual=JSON.parse(run('--json','pack',folder))
    assert.equal(manual.status,'packed')
    await trial(folder,null,'1.0.2')
    assert.equal(evidence.trials.at(-1).checkpoint.revision,manual.project.revision)
    await trial(path.join(folder,manual.file),null,'1.0.2')
    assert.equal(evidence.trials.at(-1).inputs[0].revision,manual.sha256)
    evidence.manual=manual
    console.log('PASS model failure, consent, revision, reload, independent manual packaging')
  }finally{
    server.close()
    for(const dir of created){
      for(const name of readdirSync(dir)){
        if(!['main.js','plugin.json'].includes(name)&&!/^task-meter-1\.0\.[012](-[a-f0-9]{32})?\.zip$/.test(name))continue
        const file=path.join(dir,name)
        if(existsSync(file))unlinkSync(file)
      }
      rmdirSync(dir)
    }
  }
}
