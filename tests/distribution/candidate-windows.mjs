// Smoke test the actual distribution without a WebView debugging port.
import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
import assert from 'node:assert/strict'
import {execFileSync,spawn} from 'node:child_process'
import {createHash} from 'node:crypto'
import {once} from 'node:events'
import {mkdir,mkdtemp,readFile,readdir,rm,writeFile} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {sleep,until} from '../helpers/windows.mjs'

assert.equal(os.userInfo().username.toLowerCase(),'wdagutilityaccount')
const exe=process.env.RMT_WORKBENCH_EXE
assert.ok(path.isAbsolute(exe))
console.log('release sha256',createHash('sha256').update(await readFile(exe)).digest('hex'))
const home=await mkdtemp(path.join(os.tmpdir(),'rmt-shipped-'))
const file=path.join(createMacroStore(home),'library.json'),logs=path.join(home,'logs')
const library=JSON.stringify({version:1,items:[{kind:'macro',id:'first',name:'smoke',
  triggers:[{kind:'startup',id:'start',enabled:true}],
  steps:[{kind:'tool',id:'calc',plugin:'rmt-basic',server:'basic',rawName:'calculate',args:{expression:'23 * 37'}}]}]})
try {
  await mkdir(path.dirname(file))
  await writeFile(file,library)
  for(let i=1;i<=3;i++){
    const crash=i===3
    if(crash){
      const fixture=JSON.parse(library)
      fixture.items[0].name='crash'
      const step=fixture.items[0].steps[0]
      step.rawName='wait'
      step.args={milliseconds:9000}
      await writeFile(macroFile(home,'library.json'),JSON.stringify(fixture))
    }
    const expected=await readFile(i===1?file:macroFile(home,'library.json'),'utf8')
    const env={...process.env,RMT_WORKBENCH_HOME:home}
    delete env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
    const began=Date.now()
    const child=spawn(exe,[],{env,cwd:path.dirname(exe),stdio:'inherit'})
    const exit=once(child,'exit')
    try{
      await until('startup execution '+i,async()=>{
        const files=(await readdir(logs)).filter(n=>n.endsWith('.jsonl'))
        const text=(await Promise.all(files.map(n=>readFile(path.join(logs,n),'utf8')))).join('')
        return crash?text.includes('自动触发「crash」'):text.split('运行完成「smoke」').length===i+1
      },30000)
      if(crash){
        await sleep(750)
        assert.equal(child.exitCode,null)
      }else console.log('PASS packaged startup to completed calculation and flushed log',i,Date.now()-began,'ms')
    }finally{
      if(child.exitCode===null)child.kill()
      await exit
    }
    await sleep(1500)
    assert.equal(await readFile(macroFile(home,'library.json'),'utf8'),expected)
    assert.equal(await readFile(file,'utf8'),library)
    if(crash){
      const names=execFileSync('powershell.exe',['-NoProfile','-Command',
        'Get-CimInstance Win32_Process -Filter "ParentProcessId='+child.pid+'" | Where-Object Name -like "rmt-*" | ForEach-Object Name'],
        {encoding:'utf8',windowsHide:true}).trim()
      assert.equal(names,'')
      console.log('PASS packaged host force-closed after wait macro triggered, no residual RMT children')
    }
  }
}finally{
  if(path.dirname(home)===path.resolve(os.tmpdir()))await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
}
