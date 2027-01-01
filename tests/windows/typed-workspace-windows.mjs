import assert from 'node:assert/strict'
import {execFileSync,execSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {copyFileSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {launch,setValue} from '../helpers/windows.mjs'
import {workspaceManagement} from '../helpers/workspace-management.mjs'

assert.match(process.env.RMT_ARCHITECTURE_DESKTOP||'',/^RmtArchitecture-/)
assert.equal(process.env.RMT_REVIEW_FIXTURES,'1')
const dir=mkdtempSync(path.join(os.tmpdir(),'rmt-typed-'))
const kit=path.join(dir,'kit'),home=path.join(dir,'profile'),appDir=path.join(dir,'app')
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
const archive=path.resolve('dist/rmt-plugin-kit-1.5.0.zip')
const opts={cwd:dir,windowsHide:true,encoding:'utf8'}
const run=(...args)=>execFileSync(process.execPath,[path.join(kit,'rmt.mjs'),...args],opts)
const digest=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
const output=path.resolve('dist/typed-workspace')
const result={windows:os.release(),node:process.version,kit:digest(archive),packages:[],subscriptions:[]}
let app
try{
  mkdirSync(kit)
  execFileSync('tar.exe',['-xf',archive,'-C',kit],opts)
  run('init','board','typed')
  run('init','note','custom')
  const project={...opts,cwd:path.join(dir,'board'),stdio:'inherit'}
  execSync('npm ci --ignore-scripts --no-audit --no-fund',project)
  execSync('npm run build',project)
  execSync('npm test',project)
  mkdirSync(output,{recursive:true})
  const packages=[]
  for(const folder of ['board/dist','note']){
    const report=JSON.parse(run('check',folder))
    assert.deepEqual(report.files.sort(),['layout.html','main.js','plugin.json','style.css'])
    run('pack',folder)
    const file=report.name+'-'+report.version+'.zip'
    const zip=path.join(output,file)
    copyFileSync(path.join(dir,folder,file),zip)
    assert.deepEqual(execFileSync('tar.exe',['-tf',zip],opts).trim().split(/\r?\n/).sort(),report.files)
    packages.push(zip)
    result.packages.push({file,sha256:digest(zip),permissions:report.permissions})
  }
  mkdirSync(path.join(appDir,'plugins'),{recursive:true})
  for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll','plugins/rmt-workbench-ui.zip'])
    copyFileSync(path.join(source,file),path.join(appDir,file))
  app=await launch({home,port:9674,cwd:appDir,executable:path.join(appDir,'rmt-workbench.exe')})
  const shell=app.main
  const role=id=>'document.querySelector("[data-role='+id+']")'
  async function click(id){
    const el=role(id)
    await shell.wait(el+'?.getClientRects().length&&!'+el+'.disabled&&!'+el+'.closest("[inert]")')
    await shell.eval(el+'.click();true')
  }
  if(await shell.eval('document.body.classList.contains("collapsed")'))await click('sidebar-toggle')
  // Count actual channel subscriptions and releases without changing delivery.
  await shell.eval("import('/sdk/platform/task-runtime.js').then(({taskService})=>{"+
    "window.liveReaders=0;const connect=taskService.connect;taskService.connect=async(...args)=>{"+
    "const channel=await connect(...args);const subscribe=channel.subscribe;channel.subscribe=fn=>{"+
    "const off=subscribe(fn);liveReaders++;return ()=>{off();liveReaders--}};return channel}})")
  const {toggle}=workspaceManagement(app)
  async function verify(name,enabled,count){
    const frame='document.querySelector("iframe[data-workspace='+name+']")'
    await shell.wait('!!'+frame+'==='+enabled+' && window.liveReaders==='+count)
    result.subscriptions.push(await shell.eval('window.liveReaders'))
    if(enabled){
      assert.equal(await shell.eval(frame+'.contentDocument===null && '+frame+'.sandbox.value==="allow-scripts allow-forms"'),true)
      return shell.workspace(name)
    }
  }
  async function preview(file){
    await click('updates')
    await shell.wait('!!'+role('updates-choose')+'&&!document.querySelector(".updates-body").inert')
    const dom=await shell.send('DOM.getDocument')
    const input=await shell.send('DOM.querySelector',{nodeId:dom.result.root.nodeId,selector:'[data-role=updates-file]'})
    await shell.send('DOM.setFileInputFiles',{nodeId:input.result.nodeId,files:[file]})
    await shell.wait('!!'+role('updates-trust'))
    assert.ok((await shell.eval('document.querySelector(".updates-body").textContent')).includes(digest(file)))
  }
  for(const [i,file] of packages.entries()){
    await preview(file)
    await click('updates-trust')
    await click('updates-confirm')
    await click('updates-close')
    if(i===0){
      const page=await verify('reading-board',true,1)
      await page.wait('document.querySelectorAll("tbody tr").length===3 && document.querySelectorAll("ul li").length===3')
      const colors='["body","button","input","li","td","section","dialog","output"].map(s=>getComputedStyle(document.querySelector(s)).color)'
      result.dark=await page.eval(colors)
      await click('theme')
      await page.wait('matchMedia("(prefers-color-scheme: light)").matches')
      result.light=await page.eval(colors)
      assert.ok(result.light.every((color,index)=>color!==result.dark[index]))
      await setValue(page,'form input','围城')
      await page.eval('document.querySelector("form").requestSubmit();true')
      await page.wait('document.querySelector("output").textContent.includes("围城")&&document.querySelectorAll("tbody tr").length===4')
      await shell.wait('document.querySelector(".toast").textContent.includes("已加入阅读清单")')
      await page.eval('document.querySelector("td button").click();document.querySelector("nav button:last-child").click();document.querySelector("input[type=checkbox]").click();document.querySelector("nav button").click();true')
      assert.equal(await page.eval('document.querySelectorAll("tbody tr").length'),3)
      await page.eval('document.querySelector("section>button").click();true')
      await page.wait('document.querySelector("dialog").open')
      await page.eval('document.querySelector("dialog button:last-child").click();true')
      await page.wait('document.querySelector("output").textContent.includes("已清理")')
      await toggle('reading-board',false)
      await verify('reading-board',false,0)
      await toggle('reading-board',true)
      await verify('reading-board',true,1)
      await toggle('reading-board',false)
      await verify('reading-board',false,0)
    }else{
      const page=await verify('focus-note',true,0)
      await setValue(page,'textarea','独立页面')
      await page.wait('document.querySelector("output").textContent==="4 / 120"')
      await toggle('focus-note',false)
      await verify('focus-note',false,0)
    }
  }
  // A script-based MCP package may require an external Node version. Only
  // inspect the archive. The two browser workspaces need no such runtime.
  const demo=path.join(kit,'examples/task-demo')
  const manifest=path.join(demo,'plugin.json')
  const doc=JSON.parse(readFileSync(manifest))
  doc.extensions['local.rmt.workbench'].requires.runtime={node:'>=9999'}
  writeFileSync(manifest,JSON.stringify(doc))
  assert.match(JSON.parse(run('check',demo)).runtime,/>=9999.*工具无法启动/)
  const probe=path.join(dir,'demo.zip')
  execFileSync('tar.exe',['-a','-cf',probe,'--','plugin.json','mcp.json','server.mjs','plugin.mjs','tasks.mjs'],{...opts,cwd:demo})
  await preview(probe)
  result.runtime=await shell.eval('document.querySelector(".updates-body small.update-warning")?.textContent')
  assert.match(result.runtime,/Node.js >=9999.*task-demo.*工具无法启动/)
  await click('updates-back')
  await click('updates-close')
  writeFileSync(path.join(output,'evidence.json'),JSON.stringify(result,null,2)+'\n')
  console.log('PASS typed and custom workspaces',result)
}catch(error){
  if(app)console.error(await app.main.eval('document.body.innerText.slice(-800)').catch(()=>''),app.logs)
  throw error
}finally{
  try{await app?.close()}finally{rmSync(dir,{recursive:true,force:true,maxRetries:8,retryDelay:300})}
}
