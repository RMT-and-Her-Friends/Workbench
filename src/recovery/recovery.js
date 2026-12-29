import {request,exit} from './protocol.js'
const out=document.querySelector('pre')
const run=fn=>async()=>{try{await fn()}catch(e){out.textContent=e.detail||e.message}}
const on=(name,fn)=>document.getElementById(name).onclick=run(fn)
window.rmtRequestClose=exit
on('exit',exit)
on('reset',async()=>{await request('updates.resetUI');out.textContent='已重置，请退出后重新启动。'})
async function refresh(){
 const {plugins,pluginWarnings:warnings=[]}=await request('tools.catalog')
 const list=document.querySelector('#plugins')
 list.replaceChildren()
 out.textContent=['已发现 '+plugins.length+' 个插件',...warnings].join('\n')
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
 const kind=file.name.endsWith('.rmtui')?'frontend':'plugin'
 const {ticket,chunk}=await request('updates.begin',{kind,size:file.size})
 for(let offset=0;offset<file.size;offset+=chunk){
  const bytes=new Uint8Array(await file.slice(offset,offset+chunk).arrayBuffer())
  let raw=''
  for(let i=0;i<bytes.length;i+=8192)raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
  await request('updates.append',{ticket,offset,data:btoa(raw)})
 }
 const info=await request('updates.preview',{ticket})
 if(!confirm('安装 '+(info.name||'工作台界面')+' '+info.version+'？仅安装来源可信的包。'))return request('updates.cancel',{ticket})
 await request('updates.install',{ticket})
 await refresh()
 out.textContent+='\n安装完成。工作台界面需重新启动。'
})
run(refresh)()
