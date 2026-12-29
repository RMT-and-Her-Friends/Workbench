// Only the child window evaluates the project's source. No host port is passed.
function child() {
  const send=(level,...args)=>{
    const text=args.map(value=>{
      try{return typeof value==='string'?value:JSON.stringify(value)??String(value)}
      catch{return String(value)}
    }).join(' ').slice(0,1600)
    parent.postMessage({kind:'studio-log',level,text},'*')
  }
  for(const key of ['log','warn','error','info'])console[key]=(...a)=>send(key,...a)
  window.addEventListener('error',e=>send('error',e.message+(e.lineno?' · 行 '+e.lineno:'')))
  window.addEventListener('unhandledrejection',e=>send('error',e.reason?.message??e.reason))
  const files=JSON.parse(document.getElementById('project').textContent)
  const doc=JSON.parse(files['plugin.json'])
  const front=doc.extensions['local.rmt.workbench'].frontend
  const area=new Map(), clean=[], controller=new AbortController()
  const own=fn=>{if(typeof fn==='function')clean.push(fn);return fn}
  addEventListener('pagehide',()=>{controller.abort();for(const fn of clean.reverse())try{fn()}catch{}})
  function store(permission){
    const key=k=>permission+'/'+k
    const check=()=>{if(!front.permissions?.includes(permission))throw Error('未声明权限 '+permission)}
    return {
      get(k){check();return structuredClone(area.get(key(k)))},
      set(k,v){check();area.set(key(k),structuredClone(v))},
      delete(k){check();area.delete(key(k))}
    }
  }
  const listen=(target,name,cb,opts)=>{
    target.addEventListener(name,cb,opts)
    return own(()=>target.removeEventListener(name,cb,opts))
  }
  const mount=(id,el)=>{
    if(!front.views.includes(id))throw Error('未声明视图 '+id)
    const slot=Array.from(document.querySelectorAll('[data-preview-slot]')).find(n=>n.dataset.previewSlot===id)
    ;(slot||document.body).append(el)
    return own(()=>el.remove())
  }
  const ctx={
    id:doc.name,signal:controller.signal,onDispose:own,subscriptions:{add:own},
    notify:m=>send('info',m),storage:store('storage'),configuration:store('configuration'),
    views:{mount,h(tag,cls,...children){const el=document.createElement(tag);if(cls)el.className=cls;el.append(...children);return el}},
    workspace:front.layout?{listen,register(){},commands:{setKeymap(){},register(){return ()=>{}}}}:undefined,
    services:{get(){},async discover(){send('warn','仅模拟服务发现，未连接真实服务。')}},
    events:{on:()=>()=>{},emit:k=>send('log',k)},
    tasks:{subscribe(fn){
      if(!front.permissions.some(p=>['tasks.summary','tasks.read'].includes(p)))throw Error('缺少任务读取权限')
      fn({active:[{name:'示例任务',state:'running'}],recent:[]})
      send('info','任务摘要来自模拟数据。')
      return ()=>{}
    }}
  }
  async function run(){
    const style=document.createElement('style')
    style.textContent=files['style.css']||''
    document.head.append(style)
    if(front.layout){
      const template=document.createElement('template')
      template.innerHTML=files['layout.html']
      const views=Array.from(template.content.querySelectorAll('template[data-view]'))
      if(views.length)for(const view of views)document.body.append(view.content.cloneNode(true))
      else document.body.append(template.content.cloneNode(true))
    }else{
      const bar=document.createElement('div')
      bar.className='slot';bar.dataset.previewSlot='titlebar'
      bar.append('标题栏预览')
      document.body.append(bar)
    }
    const imports={}
    for(const [file,raw] of Object.entries(files)){
      if(!file.endsWith('.js'))continue
      const body=raw.replace(/(\bfrom\s*|\bimport\s*(?:\(\s*)?)(["'])\.\/([a-zA-Z0-9_-]+\.js)\2/g,'$1$2studio:$3$2')
      const url=URL.createObjectURL(new Blob([body+'\n//# sourceURL=studio/'+file],{type:'text/javascript'}))
      imports['studio:'+file]=url
      own(()=>URL.revokeObjectURL(url))
    }
    const map=document.createElement('script')
    map.type='importmap';map.textContent=JSON.stringify({imports});document.head.append(map)
    const entry='studio:main.js'
    const mod=await import(entry)
    if(typeof mod.activate!=='function')throw Error('main.js 没有导出 activate 函数。')
    own(await mod.activate(ctx))
    send('ready','已启动 '+ctx.id+' · 使用模拟 SDK')
  }
  run().catch(e=>send('error',(e.message||String(e))+'\n'+(e.stack||'').split('\n').filter(x=>x.includes('studio/')).slice(0,3).join('\n')))
}
export function renderPreview(host,files){
  const frame=document.createElement('iframe')
  frame.title='插件隔离预览'
  frame.setAttribute('sandbox','allow-scripts')
  frame.referrerPolicy='no-referrer'
  frame.srcdoc=`<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' blob:; style-src 'unsafe-inline'; img-src data: blob:; form-action 'none'; base-uri 'none'; connect-src 'none'">
<style>html{color-scheme:dark}body{margin:0;color:#e5e7ed;background:#181b21;font:14px system-ui}.slot{display:flex;align-items:center;justify-content:space-between;padding:16px 18px;background:#252934;color:#aebad0}.slot button{font:inherit;border-radius:7px;background:#303949;border:1px solid #465062;color:#eee;padding:7px 12px}</style>
<body><script type="application/json" id="project">${JSON.stringify(files).replaceAll('<','\\u003c')}</script><script>(${child.toString()})()</script></body></html>`
  host.replaceChildren(frame)
  return frame
}
