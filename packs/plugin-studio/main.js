import {openPluginUpdates} from '../../sdk/workspace.js'
import {setupAI} from './ai-panel.js'
import {templates,create} from './templates.js'
import {topics} from './reference.js'
import {renderPreview} from './preview.js'
import {idPattern,versionPattern,modulePattern,parse,inspect,human,pathList} from './inspect.js'

const paths={
 spark:'M10 3l2.6 6.4L19 12l-6.4 2.6L10 21l-2.6-6.4L1 12l6.4-2.6zM19 1v6m-3-3h6',
 code:'M7 7l-5 5 5 5M17 7l5 5-5 5M14 4l-4 16',plus:'M5 12h14M12 5v14',
 upload:'M3 15v5h18v-5M12 16V3M6 9l6-6 6 6',save:'M4 3h13l4 4v14H3V3h1M8 3v6h8V3M7 21v-8h10v8',
 book:'M12 6Q7 3 2 5v15q5-2 10 1 5-3 10-1V5q-5-2-10 1v15',
 play:'M6 4l14 8-14 8z',stop:'M6 6h12v12H6z',close:'M6 6l12 12M6 18L18 6',
 package:'M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10M7 5l10 5v4',
 box:'M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10',
 settings:'M4 7h10m4 0h2M4 17h3m4 0h9M18 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M11 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
 chevron:'M6 9l6 6 6-6',fileplus:'M14 2H5v20h14V7zM14 2v5h5M9 14h6m-3-3v6',
 grid:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
 search:'M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 15l6 6',copy:'M8 8h13v13H8zM16 4V2H2v14h2',
 trash:'M3 6h18M6 6l1 15h10l1-15M9 6V3h6v3m-5 4v7m4-7v7',expand:'M3 9V3h6M15 3h6v6M21 15v6h-6m-6 0H3v-6',
 check:'M21 12a9 9 0 1 1-5-8M8 11l4 4L22 4',monitor:'M2 4h20v13H2zM8 21h8m-4-4v4',
 refresh:'M20 6v5h-5M4 18v-5h5M20 11a8 8 0 0 0-15-3M4 13a8 8 0 0 0 15 3',
 counter:'M4 8h16M4 16h16M10 3L7 21M17 3l-3 18',file:'M14 2H5v20h14V7zM14 2v5h5',
 note:'M4 3h16v12l-6 6H4zM14 21v-6h6M8 8h8M8 12h5',tasks:'M3 6l2 2 3-4M3 15l2 2 3-4M11 6h10M11 15h10'
}
const $=id=>document.getElementById(id)
const element=(tag,text='',cls='')=>{const el=document.createElement(tag);el.textContent=text;if(cls)el.className=cls;return el}
function icon(name){
  const svg=document.createElementNS('http://www.w3.org/2000/svg','svg')
  svg.setAttribute('viewBox','0 0 24 24')
  svg.setAttribute('aria-hidden','true')
  const path=document.createElementNS(svg.namespaceURI,'path')
  path.setAttribute('d',paths[name]||paths.file)
  svg.append(path);return svg
}
function button(text,fn,cls=''){
  const el=element('button',text,cls)
  el.type='button';el.onclick=fn;return el
}
function badge(name){
  const type=name.split('.').pop()
  return element('span',({js:'JS',html:'<>',css:'#',json:'{}'})[type]||'·','badge '+type)
}
const message=e=>e?.detail||e?.message||String(e)
const esc=s=>s.replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;')
const reserved=new Set(['plugin.json','main.js','layout.html','style.css'])
const lexer=/("(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`)|(\/\/[^\n]*|\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->)|\b(import|from|export|function|const|let|async|await|if|else|return|new|true|false|null|for|of|class|try|catch|throw|default|switch|case|typeof|in|var|while)\b|\b(\d+(?:\.\d+)?)\b|([A-Za-z_$][\w$]*)(?=\s*\()/g
function colorize(src){
  if(src.length>65000)return esc(src)
  let out='',i=0
  for(const m of src.matchAll(lexer)){
    const cls=m[1]?'str':m[2]?'comment':m[3]?'kw':m[4]?'num':'fun'
    out+=esc(src.slice(i,m.index))+'<span class="'+cls+'">'+esc(m[0])+'</span>'
    i=m.index+m[0].length
  }
  return out+esc(src.slice(i))
}
export async function activate(ctx){
  document.querySelectorAll('[data-icon]').forEach(el=>el.prepend(icon(el.dataset.icon)))
  const code=$('code'),modal=$('modal'),content=$('content'),actions=$('buttons'),panels=document.querySelector('.panels')
  const listen=ctx.workspace.listen
  let projects=[],active,files,current='main.js',revision=0,stored=0,debounce,tipTimer,frame,readyTimer,runState,runSource,busy=false
  let undoAI,previewError=''
  const indexKey='projects.v1',prefix='draft.'
  const key=()=>Date.now().toString(36)+Math.random().toString(36).slice(2,7)
  function tip(s){
    clearTimeout(tipTimer);$('toast').textContent=s;$('toast').hidden=false
    tipTimer=setTimeout(()=>$('toast').hidden=true,3400)
  }
  function report(e){
    if(modal.open)$('issue').textContent=message(e)
    else{tip(message(e));log('error',message(e));tab(false)}
  }
  const guard=fn=>async e=>{try{await fn(e)}catch(err){report(err)}}
  const click=(id,fn)=>$(id).onclick=guard(fn)
  function popup(title,guide=false){
    if(modal.open)modal.close()
    modal.classList.toggle('guide',guide)
    $('dialogTitle').textContent=title
    $('issue').textContent=''
    actions.replaceChildren();content.replaceChildren()
    modal.showModal()
  }
  const action=(title,fn,cls='')=>actions.append(button(title,guard(fn),cls))
  function field(label,value,id){
    const caption=element('label',label),input=element('input')
    input.spellcheck=false;input.id=id;input.value=value;caption.htmlFor=id
    content.append(caption,input);return input
  }
  async function copy(text){
    if(!text)return
    try{await globalThis.workspaceClipboard.writeText(text)}
    catch{
      const t=element('textarea');t.value=text;t.style.cssText='position:fixed;left:-9999px'
      ;(modal.open?content:document.body).append(t);t.select()
      const ok=document.execCommand('copy');t.remove()
      if(!ok)throw Error('复制未完成，请选中文字后按 Ctrl+C。')
    }
    if(modal.open)$('issue').textContent='已复制'
    else tip('已复制')
  }
  function tab(problems){
    $('problemsTab').classList.toggle('active',problems)
    $('consoleTab').classList.toggle('active',!problems)
    $('problems').hidden=!problems;$('logs').hidden=problems;$('clear').hidden=problems
  }
  function log(level,text){
    const row=element('div','','msg '+level)
    row.append(element('time',new Date().toTimeString().slice(0,8)),element('span',text))
    const logs=$('logs')
    logs.append(row)
    while(logs.children.length>80)logs.firstChild.remove()
    logs.scrollTop=logs.scrollHeight
  }
  function titleOf(project){
    const same=projects.filter(p=>p.name===project.name)
    return project.title+' · '+project.name+(same.length>1?'  ('+(same.indexOf(project)+1)+')':'')
  }
  function details(){
    const {doc,front}=parse(files)
    const name=typeof doc?.name==='string'?doc.name:active.name
    const title=typeof doc?.displayName==='string'?doc.displayName:name
    $('projectName').textContent=title
    $('projectVersion').textContent='v'+String(doc?.version||'—')
    $('projectVersion').title=name
    $('packageInfo').textContent=name
    $('packageInfo').title=(front?.layout?'独立工作区':'界面插件')+' · '+name
    $('projects').replaceChildren(...projects.map(p=>{
      const opt=element('option',titleOf(p));opt.value=p.id;opt.selected=p===active;return opt
    }))
  }
  function status(text,warn=false){
    $('saved').textContent=text
    $('saved').classList.toggle('warn',warn)
  }
  let queue=Promise.resolve()
  const saveIndex=()=>ctx.storage.set(indexKey,{projects:projects.map(p=>({...p})),active:active.id})
  function flush(){
    clearTimeout(debounce)
    const write=async()=>{
      if(!active||revision===stored)return
      const r=revision,project=active
      const {doc}=parse(files)
      if(typeof doc?.name==='string'&&idPattern.test(doc.name))project.name=doc.name
      if(typeof doc?.displayName==='string'&&doc.displayName.trim())project.title=doc.displayName.slice(0,60)
      project.file=current
      try{
        await ctx.storage.set(prefix+project.id,{...files})
        await saveIndex()
        if(active===project){
          stored=r
          if(revision===r){status('草稿已保存');details()}
        }
      }catch(e){
        status('保存失败 · 请先导出 ZIP',true)
        throw Error('草稿保存失败，请保留当前页面并先导出文件。'+message(e))
      }
    }
    queue=queue.then(write,write)
    return queue
  }
  function modified(){
    undoAI=null;$('revertAI').hidden=true
    previewError=''
    revision++
    status('正在保存…',true)
    if(frame && runSource!==revision){$('refresh').classList.add('warn');$('refresh').title='代码已更改，重新运行'}
    clearTimeout(debounce)
    debounce=setTimeout(()=>flush().catch(report),500)
  }
  function diagnose(show=false){
    const checks=inspect(files),items=[...checks.errors,...checks.warnings]
    const {errors,warnings,bytes}=checks
    $('amount').textContent=items.length
    $('repairAI').hidden=!errors.length&&!previewError
    $('issues').textContent=items.length?errors.length+' 错误 · '+warnings.length+' 提示':'结构正常'
    $('issues').className=errors.length?'error':warnings.length?'warn':''
    $('size').textContent=Object.keys(files).length+' 文件 · '+human(bytes)
    const box=$('problems')
    box.replaceChildren()
    if(!items.length)box.append(element('p','清单和文件结构检查通过。请运行预览检验脚本。','ready'))
    for(const item of items){
      box.append(button(item.file+'  '+item.message,()=>{if(Object.hasOwn(files,item.file))openFile(item.file)},errors.includes(item)?'error':'warn'))
    }
    if(show){panels.classList.remove('focus');tab(true)}
    return checks
  }
  function cursor(){
    const left=code.value.slice(0,code.selectionStart)
    $('position').textContent='行 '+left.split('\n').length+'，列 '+(left.length-left.lastIndexOf('\n'))
  }
  function sync(){
    $('lines').scrollTop=code.scrollTop
    $('paint').scrollTop=code.scrollTop
    $('paint').scrollLeft=code.scrollLeft
  }
  function repaint(){
    $('paint').innerHTML=colorize(code.value)+'\n'
    $('lines').textContent=code.value.split('\n').map((_,i)=>i+1).join('\n')+'\n'
    sync();cursor()
  }
  function tree(){
    $('files').replaceChildren(...pathList(files).map(name=>{
      const item=button('',()=>openFile(name),name===current?'selected':'')
      item.prepend(badge(name),document.createTextNode(name))
      item.dataset.file=name
      item.title=name
      return item
    }))
    $('activeFile').replaceChildren(badge(current),document.createTextNode(current))
    $('remove').hidden=reserved.has(current)
    $('mode').textContent=current.endsWith('.js')?'JavaScript':current.split('.').pop().toUpperCase()
  }
  const positions=new Map()
  function openFile(name){
    if(current)positions.set(current,[code.selectionStart,code.selectionEnd,code.scrollLeft,code.scrollTop])
    $('searchbox').hidden=true
    current=name;active.file=name
    code.value=files[name]
    tree();repaint()
    const [a,b,x,y]=positions.get(name)||[0,0,0,0]
    code.setSelectionRange(a,b);code.scrollTo(x,y);cursor();sync()
  }
  function resetPreview(){
    stop()
    const empty=element('div','','empty')
    empty.append(element('strong','预览已暂停'),element('div','仅运行你信任的代码。'),button('运行预览',guard(run),'run'))
    $('preview').replaceChildren(empty)
  }
  async function selectProject(project,data){
    const read=data??await ctx.storage.get(prefix+project.id)
    if(!read||typeof read['main.js']!=='string'||typeof read['plugin.json']!=='string')throw Error('项目内容不可用，请尝试重新导入。')
    undoAI=null;$('revertAI').hidden=true;previewError=''
    active=project;files={...read};revision=stored=0;positions.clear();current=''
    $('logs').replaceChildren();tab(false);resetPreview()
    details();openFile(Object.hasOwn(files,project.file)?project.file:'main.js');diagnose()
    if(data){revision++;await flush()}else{await saveIndex();status('草稿已保存')}
  }
  async function addProject(data){
    await flush()
    const {doc}=parse(data)
    const project={id:key(),name:doc.name,title:typeof doc.displayName==='string'?doc.displayName:doc.name,file:'main.js'}
    projects.push(project)
    await selectProject(project,data)
  }
  function stop(){
    clearTimeout(readyTimer);frame=null;runState='stopped'
    $('preview').replaceChildren()
    $('stop').disabled=true
    $('refresh').classList.remove('warn');$('refresh').title='重新运行'
  }
  function run(){
    panels.classList.remove('focus')
    previewError=''
    const {errors}=diagnose()
    if(errors.length){resetPreview();tab(true);return}
    stop();tab(false);$('logs').replaceChildren()
    runSource=revision;runState='starting'
    $('stop').disabled=false
    frame=renderPreview($('preview'),files)
    readyTimer=setTimeout(()=>{
      if(runState!=='starting')return
      if(runSource===revision){previewError='预览启动超时。请检查入口和依赖。';$('repairAI').hidden=false}
      resetPreview();log('error','预览启动超时。请检查入口和依赖。')
    },5200)
  }
  listen(window,'message',e=>{
    if(!frame||e.source!==frame.contentWindow||e.data?.kind!=='studio-log')return
    const {level,text}=e.data
    if(typeof text!=='string'||!['log','info','error','warn','ready'].includes(level))return
    if(level==='ready'||level==='error'){
      runState=level;clearTimeout(readyTimer)
    }
    if(level==='error'&&revision===runSource){
      previewError=text.slice(0,1600);$('repairAI').hidden=false
    }
    log(level,text.slice(0,1600))
  })

  const close=()=>modal.close()
  function meta(){
    const {doc,front}=parse(files)
    if(!doc||!front||typeof front!=='object')throw Error('请先修复 plugin.json 的 frontend 声明。')
    return {doc,front}
  }
  function manifest(doc){
    files['plugin.json']=JSON.stringify(doc,null,2)+'\n'
    if(current==='plugin.json'){code.value=files[current];repaint()}
    modified();details();diagnose()
  }
  function identity(title,name,version){
    if(!title||title.length>60)throw Error('请填写 1 到 60 个字的显示名称。')
    if(!idPattern.test(name)||name==='plugin-studio')throw Error('请用小写字母开头，后续可使用小写字母、数字、短横线或下划线。不能与助手重名。')
    if(!versionPattern.test(version))throw Error('请使用三段版本号，例如 1.0.1。')
  }
  function newProject(){
    popup('新建插件')
    const grid=element('div','','templates')
    content.append(grid)
    const title=field('显示名称','','titleInput'),name=field('插件标识','','nameInput')
    let chosen
    for(const [kind,label,detail,base,symbol] of templates){
      const item=button('',()=>{
        chosen=kind
        for(const b of grid.children)b.classList.toggle('chosen',b===item)
        let id=base,n=1
        while(projects.some(p=>p.name===id))id=base+'-'+(++n)
        title.value=label+(n>1?' '+n:'');name.value=id
      })
      item.dataset.template=kind
      const heading=element('strong',label);heading.prepend(icon(symbol))
      item.append(heading,element('small',detail));grid.append(item)
    }
    grid.firstChild.click()
    content.append(element('p','创建后会启动模拟预览。草稿只保存在本机。'))
    action('取消',close)
    action('创建项目',async e=>{
      const t=title.value.trim(),id=name.value.trim()
      identity(t,id,'1.0.0')
      if(projects.some(p=>p.name===id))throw Error('已存在相同标识的项目，请换一个标识。')
      const btn=e.currentTarget;btn.disabled=true
      try{await addProject(create(chosen,id,t));close();run()}finally{btn.disabled=false}
    },'primary')
  }
  function manage(){
    const parsed=parse(files),doc=parsed.doc
    popup('项目设置')
    if(projects.length>1)action('删除草稿',()=>{
      popup('删除本地草稿？')
      content.append(element('p',titleOf(active)+' 的所有本地编辑都将删除。已导出的 ZIP 和已安装插件不受影响。'))
      action('保留',close)
      action('确认删除',async()=>{
        const old=active
        await flush()
        const next=projects.find(p=>p!==old)
        const read=await ctx.storage.get(prefix+next.id)
        if(!read)throw Error('无法读取其他项目，已取消删除。')
        projects=projects.filter(p=>p!==old)
        await selectProject(next)
        await ctx.storage.delete(prefix+old.id)
        close()
      },'error')
    },'error')
    action('关闭',close)
    if(!parsed.front){content.append(element('p','请先修复清单中的 frontend 声明。'));return}
    const title=field('显示名称',doc.displayName||doc.name,'titleInput')
    const name=field('插件标识',doc.name,'nameInput')
    const version=field('版本号',doc.version,'versionInput')
    content.append(element('p','发布更新时请保持标识不变并提高版本号。修改标识后，工作台会把它当成新插件。'))
    action('保存设置',async()=>{
      const t=title.value.trim(),id=name.value.trim(),v=version.value.trim()
      identity(t,id,v)
      if(parsed.front.workspace?.title===doc.displayName)parsed.front.workspace.title=t
      Object.assign(doc,{name:id,displayName:t,version:v})
      manifest(doc);await flush();close()
    },'primary')
  }
  function addModule(){
    const {doc,front}=meta()
    if(front.modules!==undefined&&!Array.isArray(front.modules))throw Error('请先修复清单里的 modules 数组。')
    popup('添加脚本模块')
    const name=field('文件名','helpers.js','moduleInput')
    content.append(element('p','自动更新清单。请在 main.js 中用相对路径导入需要的函数。'))
    action('取消',close)
    action('添加模块',()=>{
      const file=name.value.trim()
      if(!modulePattern.test(file)||Object.keys(files).some(f=>f.toLowerCase()===file.toLowerCase()))throw Error('请填写未使用的 .js 文件名，可用英文字母、数字、短横线或下划线。')
      if(Object.keys(files).length>=72)throw Error('最多可以包含 72 个文件。')
      files[file]="// 在 main.js 中从 ./"+file+" 引入 greet 函数\nexport const greet = name => '你好，' + name\n"
      front.modules=[...new Set([...(front.modules||[]),file])]
      manifest(doc);openFile(file);close()
    },'primary')
    name.select()
  }
  function removeModule(){
    if(reserved.has(current))return
    const {doc,front}=meta(),target=current
    popup('删除模块？')
    content.append(element('p','将移除 '+target+' 及其清单声明。请手动清理其他文件中的引用。'))
    action('取消',close)
    action('确认删除',()=>{
      if(Array.isArray(front.modules))front.modules=front.modules.filter(m=>m!==target)
      delete files[target];openFile('main.js');manifest(doc);close()
    },'error')
  }
  function manual(){
    popup('SDK 手册',true)
    const input=field('查找接口和示例','','query')
    input.placeholder='例如 storage、任务、模块'
    const list=element('div');list.id='topics';content.append(list)
    function filter(){
      const q=input.value.trim().toLowerCase()
      list.replaceChildren()
      for(const topic of topics){
        if(!topic.join(' ').toLowerCase().includes(q))continue
        const [group,title,help,snippet]=topic
        const item=element('details'),summary=element('summary',title)
        summary.prepend(element('span',group))
        item.append(summary,element('p',help),element('pre',snippet),button('复制代码',guard(()=>copy(snippet))))
        if(!list.children.length)item.open=true
        list.append(item)
      }
      if(!list.children.length)list.append(element('p','没有匹配的条目，请尝试接口名称或中文关键词。'))
      list.scrollTop=0
    }
    input.oninput=filter;filter();input.focus()
    action('关闭',close)
  }
  const manager=()=>{close();return openPluginUpdates()}
  async function service(){
    const api=await ctx.services.discover('studiozip',1)
    if(!api)throw Error('无法连接本地打包服务，请在插件中心检查助手是否已启用。')
    return api
  }
  async function exchange(fn){
    if(busy){tip('请先完成上一次导入或导出。');return}
    busy=true;$('export').disabled=$('import').disabled=true
    try{await fn(await service())}
    finally{busy=false;$('export').disabled=$('import').disabled=false}
  }
  async function loadPackage(){
    const file=$('picker').files[0];$('picker').value=''
    if(!file)return
    if(file.size>393216)throw Error('请选择不超过 384 KiB 的界面插件 ZIP。')
    await exchange(async api=>{
      const bytes=new Uint8Array(await file.arrayBuffer())
      let raw=''
      for(let i=0;i<bytes.length;i+=8192)raw+=String.fromCharCode(...bytes.subarray(i,i+8192))
      const data=await api.call('unpack',{data:btoa(raw)})
      const {doc,front}=parse(data)
      if(!doc||!front)throw Error('请选择带有效清单的界面插件。')
      const duplicate=projects.some(p=>p.name===doc.name)
      await addProject(data)
      log('info',duplicate?'已导入为独立副本，原项目未覆盖。':'已导入新草稿。')
      log('info','导入未执行代码。请检查来源、权限和脚本后再预览。')
      if(diagnose().errors.length)tab(true)
    })
  }
  async function exportPackage(){
    if(diagnose().errors.length){diagnose(true);tip('请先处理检查结果中的错误。');return}
    const data={...files}
    try{await flush()}catch{status('未保存 · 请保留 ZIP',true)}
    await exchange(async api=>{
      const result=await api.call('pack',{files:data})
      if(result.cancelled){tip('已取消导出');return}
      popup('已导出插件包')
      content.append(element('p',result.count+' 个文件 · '+human(result.size)))
      const out=element('p',result.path);out.id='outPath';content.append(out)
      content.append(element('p','在插件中心选择这个 ZIP，核对清单并安装，再启用插件。'))
      action('关闭',close)
      action('复制路径',()=>copy(result.path))
      action('打开插件中心',manager,'primary')
      log('ready','已导出 '+result.path)
    })
  }

  function find(){
    $('searchbox').hidden=false
    const term=$('term')
    if(code.selectionEnd>code.selectionStart)term.value=code.value.slice(code.selectionStart,code.selectionEnd).split('\n')[0]
    $('matches').textContent=''
    term.focus();term.select()
  }
  function next(){
    const t=$('term').value
    if(!t)return
    let i=code.value.indexOf(t,code.selectionEnd)
    if(i<0)i=code.value.indexOf(t)
    $('matches').textContent=i<0?'没有匹配':'共 '+(code.value.split(t).length-1)+' 处'
    if(i<0)return
    code.focus();code.setSelectionRange(i,i+t.length)
    const h=parseFloat(getComputedStyle(code).lineHeight)
    code.scrollTop=Math.max(0,(code.value.slice(0,i).split('\n').length-1)*h-code.clientHeight/2)
    sync();cursor()
  }
  function hideSearch(){$('searchbox').hidden=true;code.focus()}
  const save=async()=>{await flush();tip('草稿已保存')}
  function replaceFiles(data,file){
    resetPreview();$('logs').replaceChildren();tab(false)
    files={...data};positions.clear();current=''
    openFile(file);modified();details();diagnose()
  }
  const ai=setupAI(ctx,{
    manager,run,
    snapshot(){
      const {errors,warnings}=inspect(files)
      const checks=[...errors,...warnings].map(item=>item.file+' '+item.message)
      if(previewError)checks.unshift('预览错误 '+previewError)
      return {id:active.id,name:active.name,revision,files:{...files},file:current,title:active.title,
        selection:[code.selectionStart,code.selectionEnd],diagnostics:checks.join('\n').slice(0,4000)}
    },
    async apply(base,draft,fresh){
      await flush()
      if(base.id!==active.id||base.revision!==revision)throw Error('草稿已变化，请基于最新内容重新生成。')
      if(fresh){
        const {doc}=parse(draft.files)
        if(projects.some(p=>p.name===doc.name))throw Error('项目标识 '+doc.name+' 已存在。请调整需求，指定另一个标识。')
        await addProject(draft.files)
      }else{
        replaceFiles(draft.files,draft.changes[0].name)
        undoAI=base;$('revertAI').hidden=false
        await flush()
      }
    }
  })
  click('develop',()=>ai.open('create'))
  click('repairAI',()=>ai.open('repair'))
  click('revertAI',async()=>{
    if(!undoAI||undoAI.id!==active.id)return
    replaceFiles(undoAI.files,undoAI.file);await flush();tip('已撤销本次 AI 修改')
  })
  click('new',newProject);click('manage',manage);click('manual',manual);click('manager',manager)
  click('cancel',close);click('add',addModule);click('remove',removeModule)
  click('save',save);click('export',exportPackage)
  click('import',()=>$('picker').click())
  $('picker').onchange=guard(loadPackage)
  $('projects').onchange=guard(async e=>{
    const project=projects.find(p=>p.id===e.target.value)
    if(!project||project===active)return
    try{await flush();await selectProject(project)}finally{details()}
  })
  click('run',run);click('refresh',run);click('stop',resetPreview)
  click('find',find);click('next',next);click('hideSearch',hideSearch)
  $('term').onkeydown=e=>{if(e.key==='Enter'){e.preventDefault();next()}}
  click('validate',()=>diagnose(true));click('copy',()=>copy(files[current]))
  click('expand',()=>{panels.classList.toggle('focus');code.focus();sync()})
  click('clear',()=>$('logs').replaceChildren())
  click('consoleTab',()=>tab(false));click('problemsTab',()=>tab(true))
  code.oninput=()=>{
    files[current]=code.value
    modified();repaint();diagnose()
    if(current==='plugin.json')details()
  }
  code.onscroll=sync;code.onkeyup=code.onclick=code.onselect=cursor
  listen(document,'keydown',guard(async e=>{
    if(e.isComposing||modal.open||$('aiPanel').open)return
    const ctrl=e.ctrlKey||e.metaKey
    const key=e.key.toLowerCase()
    if(ctrl&&key==='s'){e.preventDefault();await save()}
    else if(ctrl&&key==='enter'){e.preventDefault();run()}
    else if(ctrl&&key==='f'){e.preventDefault();find()}
    else if(key==='escape'&&!$('searchbox').hidden)hideSearch()
    else if(key==='tab'&&!e.shiftKey&&e.target===code){
      e.preventDefault()
      if(!document.execCommand('insertText',false,'  ')){
        code.setRangeText('  ',code.selectionStart,code.selectionEnd,'end')
        code.oninput()
      }
    }
  }))
  ctx.workspace.register({
    async prepareDisable(){
      if(busy)throw Error('请先完成插件包导入或导出。')
      if(ai.busy())throw Error('请先停止 AI 生成或等待完成。')
      await flush()
    },
    flush,
    saved:()=>revision===stored
  })
  listen(document,'visibilitychange',()=>{
    if(document.hidden)flush().catch(report)
  })
  ctx.onDispose(()=>{clearTimeout(tipTimer);clearTimeout(debounce);stop()})
  const index=await ctx.storage.get(indexKey)
  if(index?.projects?.length){
    projects=index.projects
    await selectProject(projects.find(p=>p.id===index.active)||projects[0])
  }else{
    await addProject(create('counter','studio-counter','轻计数'))
    run()
  }
  $('packageState').textContent='连接打包服务…'
  service().then(api=>api.call('check',{})).then(()=>{
    $('packageState').textContent='打包服务已就绪'
  }).catch(e=>{
    $('packageState').textContent='打包服务不可用'
    $('packageState').className='warn';log('warn',message(e))
  })
}
