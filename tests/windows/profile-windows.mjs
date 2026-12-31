import {createMacroStore,macroFile} from '../helpers/plugin-data.mjs'
// Disposable benchmark. The process tree includes WebView2 and preinstalled MCP services.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdir,mkdtemp,writeFile,rm} from 'node:fs/promises'
import os from 'node:os'
import path from 'node:path'
import {getTargets,launch,setValue,nativeWindow,sleep,until} from '../helpers/windows.mjs'

const port=9465
const size=Number(process.env.RMT_PROFILE_MACROS||2000)
assert.ok(Number.isInteger(size)&&size>=100&&size<=10000)
function resources(pid){
  const ps=`
    $ErrorActionPreference='Stop'
    $all=Get-CimInstance Win32_Process
    $tree=@(${pid})
    do {
      $more=@($all | Where-Object { $_.ParentProcessId -in $tree -and $_.ProcessId -notin $tree } | ForEach-Object ProcessId)
      $tree+=$more
    } while ($more.Count)
    $rows=@(Get-Process -Id $tree -ErrorAction SilentlyContinue)
    [pscustomobject]@{
      count=$rows.Count
      privateMiB=[math]::Round(($rows|Measure-Object PrivateMemorySize64 -Sum).Sum/1MB,1)
      cpuSeconds=($rows|Measure-Object CPU -Sum).Sum
      when=[DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
      webviews=@($rows|Where-Object Name -eq 'msedgewebview2').Count
    }|ConvertTo-Json -Compress`
  return JSON.parse(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',ps],
    {windowsHide:true,encoding:'utf8',timeout:30000}))
}
async function measure(n){
  const home=await mkdtemp(path.join(os.tmpdir(),'rmt-profile-'))
  let app
  try {
    if(n){
      const items=[]
      for(let i=0;i<n;i++){
        const parent='group'+Math.floor(i/20)
        if(!(i%20))items.push({id:parent,name:'目录 '+i,kind:'folder',parent:null})
        items.push({id:'m'+i,parent,name:'验证宏 '+String(i).padStart(6,'0'),kind:'macro',
          steps:Array.from({length:5},(_,j)=>({kind:'return',id:'s'+i+'-'+j,value:j}))})
      }
      await mkdir(createMacroStore(home))
      await writeFile(macroFile(home,'library.json'),JSON.stringify({version:1,items}))
    }
    assert.equal((await getTargets(port)).length,0)
    const began=Date.now()
    app=await launch({home,port,readyTimeout:60000})
    const {main}=app
    const ui=expr=>main.eval(expr)
    await main.wait('!document.querySelector("[data-role=home-macro-new]").disabled && document.querySelectorAll("[data-macro-id]").length==='+n)
    const startupMs=Date.now()-began
    const metrics={n,startupMs}
    console.log('ready',metrics)
    if(n){
      const query='验证宏 '+String(n-1).padStart(6,'0')
      for(const type of ['rawKeyDown','keyUp'])await main.send('Input.dispatchKeyEvent',
        {type,key:'f',code:'KeyF',windowsVirtualKeyCode:70,modifiers:10})
      await main.wait('document.activeElement?.dataset.role==="library-find"')
      const began=Date.now()
      await setValue(main,'[data-role=library-find]',query)
      const hit='document.querySelector("[data-role=library-hit][data-owner-id=m'+(n-1)+']")'
      await main.wait(hit+'?.getClientRects().length')
      metrics.searchMs=Date.now()-began
      const clicked=Date.now()
      await ui(hit+'.click()')
      await main.wait('document.querySelector("[data-macro-id=m'+(n-1)+']").ariaCurrent==="true"')
      metrics.openMs=Date.now()-clicked
    }
    for(const factor of [1,1.25,1.5,2]){
      const width=Math.max(760,2*Math.round(760/factor)),height=Math.max(500,2*Math.round(500/factor))
      const result=await main.send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:factor,mobile:false})
      assert.ok(!result.error)
      await sleep(250)
      console.log('viewport',await ui('[innerWidth,innerHeight,devicePixelRatio]'))
      await main.wait('innerWidth==='+width+' && innerHeight==='+height+' && Math.abs(devicePixelRatio-'+factor+')<0.001')
      const roles=n?['macro-run','macro-tasks']:['home-macro-new','macro-tasks']
      for(const role of roles)assert.ok(await ui(`(()=>{
        const e=document.querySelector('[data-role=${role}]'),r=e.getBoundingClientRect()
        return r.width>0&&r.left>=0&&r.top>=0&&r.right<=innerWidth+1&&r.bottom<=innerHeight+1&&
          e.contains(document.elementFromPoint(r.left+r.width/2,r.top+r.height/2))
      })()`),role+' at '+factor)
    }
    console.log('PASS scale and primary hit targets',metrics)
    await main.send('Emulation.clearDeviceMetricsOverride')
    await ui('document.querySelector(".window-close").click()')
    await until('tray',()=>nativeWindow(app)==='hidden')
    await sleep(2500)
    const a=resources(app.child.pid)
    await sleep(15000)
    const b=resources(app.child.pid)
    assert.ok(b.count>=13 && b.webviews>0)
    const cpuOneCorePercent=100000*(b.cpuSeconds-a.cpuSeconds)/(b.when-a.when)
    console.log('PASS tray resources',JSON.stringify({...metrics,a,b,cpuOneCorePercent:+cpuOneCorePercent.toFixed(2)}))
  } finally {
    await app?.close()
    if(path.dirname(home)===path.resolve(os.tmpdir()))await rm(home,{recursive:true,force:true,maxRetries:10,retryDelay:300})
  }
}
await measure(0)
await measure(size)
