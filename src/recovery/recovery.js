import {request,exit} from './protocol.js'
const out=document.querySelector('pre')
const run=fn=>async()=>{try{await fn()}catch(e){out.textContent=e.detail||e.message}}
const on=(name,fn)=>document.getElementById(name).onclick=run(fn)
window.rmtRequestClose=exit
on('exit',exit)
on('reset',async()=>{
 const fallback=document.getElementById('bundled').hidden?'下次进入恢复页面':'改用程序随附的默认工作台'
 if(!confirm('清除已安装的工作台和回退记录，'+fallback+'？'))return
 await request('updates.resetUI')
 await refresh()
 out.textContent='已重置，请退出后重新启动。'
})
on('rollback',async()=>{
 await request('updates.rollbackUI')
 await refresh()
 out.textContent='已回退，请退出后重新启动。'
})
async function refresh(){
 const {ui,frontend,switchable}=await request('updates.status')
 document.getElementById('switch').hidden=!switchable||window.rmtRecovery
 on('switch',()=>request('updates.switchUI',{sha256:switchable,workspaces:{}}))
 const bundled=Boolean(frontend.builtinName)
 document.querySelector('#bundled code').textContent=bundled?frontend.builtinName+'.zip':''
 document.getElementById('reset').textContent=bundled?'恢复默认工作台':'清除工作台安装与回退记录'
 document.getElementById('bundled').hidden=!bundled
 const rollback=document.getElementById('rollback')
 rollback.hidden=!frontend.previousVersion
 rollback.textContent='回退到 '+frontend.previousVersion
 document.getElementById('reset').hidden=!frontend.installedVersion&&!frontend.stateWarning
 const {plugins,pluginWarnings:warnings=[]}=await request('tools.catalog')
 const list=document.querySelector('#plugins')
 list.replaceChildren()
 out.textContent=[ui.warning,frontend.stateWarning,bundled&&'默认工作台版本 '+frontend.builtinVersion,
  frontend.installedVersion&&'已安装工作台 '+frontend.installedVersion,'已发现 '+plugins.length+' 个插件',...warnings].filter(Boolean).join('\n')
 for(const p of plugins){
  const button=document.createElement('button')
  button.textContent=(p.enabled?'停用 ':'启用 ')+p.name+' '+p.version
  button.onclick=run(async()=>{
   if(!p.enabled&&!confirm('仅启用信任的插件。该插件可以本机用户身份执行代码。继续启用 '+p.name+'？'))return
   await request('plugins.setEnabled',{name:p.name,stamp:p.stamp,enabled:!p.enabled})
   await refresh()
  })
  list.append(button)
 }
 document.documentElement.dataset.ready='true'
}
on('refresh',refresh)
on('install',async()=>{
 const file=document.querySelector('input').files[0]
 if(!file)return
 const kind=file.name.toLowerCase().endsWith('.rmtui')?'frontend':'plugin'
 const {ticket,chunk}=await request('updates.begin',{kind,size:file.size})
 for(let offset=0;offset<file.size;offset+=chunk){
  const bytes=new Uint8Array(await file.slice(offset,offset+chunk).arrayBuffer())
  let raw=''
  for(let i=0;i<bytes.length;i+=8192)raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
  await request('updates.append',{ticket,offset,data:btoa(raw)})
 }
 const info=await request('updates.preview',{ticket})
 const name=info.kind==='frontend'?'工作台插件 '+(info.name||''):info.name
 const trust=info.pinned?'文件与本版默认工作台一致。':info.signed?'发布签名已验证。':'未签名，请确认来源可信。'
 if(!confirm('安装 '+name+' '+info.version+'？\n'+trust))return request('updates.cancel',{ticket})
 await request('updates.install',{ticket})
 await refresh()
 out.textContent+=info.kind==='frontend'?'\n工作台已安装，可立即切换或重新启动。':'\n插件安装完成。'
})
run(refresh)()
