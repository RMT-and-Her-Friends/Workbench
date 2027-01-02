import {Tools,toolsPage} from './tools'
import {Quick,showQuick} from './quick'
import {listen} from '@tauri-apps/api/event'
import {Transfer} from './archive'
import {archive} from './scheme'
import {Triggers} from './triggers'
import {Contents} from './folders'
import {root,manager} from './content'
import { useEffect, useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { invoke } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { Check, ChevronDown, ChevronRight, Folder, FolderPlus, Search, Moon,Sun, Minus, PanelLeft, PanelRight, Plus, Rabbit, Square, X, Zap } from 'lucide-react'
import { open,close,example,flatten,type Item,type Library } from './model'
import {Bar,Divider,NavHistory,Palette,type Menus} from './navigation'
import './style.css'
import { Macro,RunCenter,RunSettings } from './run'

import {intervals,mergeInterval} from './recording'
const preferences:Item={kind:'folder',name:'设置',id:'@preferences',parent:null,steps:[]}
const win=getCurrentWindow()
type Snapshot={revision:number;document:Library}

function App(){
  const [doc,show]=useState<Library>()
  const [message,notify]=useState('')
  useEffect(()=>{
    const sub=listen<string>('macro-message',e=>notify(e.payload))
    return ()=>{void sub.then(f=>f())}
  },[])
  const [failure,fail]=useState('')
  const [saving,busy]=useState(false)
  const [emergency,ready]=useState<{available:boolean;paused:boolean;error:string}>()
  const [creating,create]=useState<Item['kind']>()
  const current=useRef<Library|undefined>(undefined)
  const saved=useRef<Library|undefined>(undefined)
  const revision=useRef(0)
  const pending=useRef<Promise<boolean>|null>(null)

  function flush():Promise<boolean>{
    if(pending.current) return pending.current
    if(saved.current===current.current) return Promise.resolve(true)
    busy(true)
    fail('')
    pending.current=(async()=>{
      try {
        while(current.current!==saved.current){
          const document=current.current
          const request={revision:revision.current,document,operation:crypto.randomUUID()}
          const save=()=>invoke<number>('save_library',request)
          // 回执丢失时用同一个操作标识重试一次。
          revision.current=await save().catch(save)
          saved.current=document
        }
        return true
      } catch(e){ fail(String(e)); return false }
      finally {busy(false);pending.current=null}
    })()
    return pending.current
  }
  function edit(update:(next:Library)=>void){
    if(!current.current)return
    const next=structuredClone(current.current)
    update(next)
    current.current=next
    show(next)
    void flush()
  }
  useEffect(()=>{
    const poll=()=>invoke<{available:boolean;paused:boolean;error:string}>('trigger_status').then(ready).catch(e=>fail(String(e)))
    void poll()
    const timer=setInterval(poll,750)
    void invoke<{warning:boolean}>('diagnostics').then(info=>{
      if(info.warning)notify('上次运行意外中断，自动触发已暂停。无法确认输入是否已释放，请检查按键和目标窗口后再恢复。')
    }).catch(e=>fail(String(e)))
    invoke<Snapshot>('load_library').then(s=>{
      revision.current=s.revision
      current.current=saved.current=s.document
      show(s.document)
    }).catch(e=>fail(String(e)))
    const detach=win.onCloseRequested(async event=>{
      if(current.current!==saved.current){
        event.preventDefault()
        if(await flush()) await win.close()
      }
    })
    return ()=>{clearInterval(timer);void detach.then(f=>f())}
  },[])
  const ws=doc?.workspace
  const item=ws?.active===preferences.id?preferences:ws?.active===toolsPage.id?toolsPage:ws?.active===archive.id?archive:ws?.active===manager.id?manager:ws?.active===root.id?root:doc?.items.find(it=>it.id===ws?.active)
  const parent=item===preferences||item===toolsPage||item===archive||item===manager||item===root?null:item?.kind==='folder'?item.id:item?.parent??null
  const [sidebar,setSidebar]=useState<HTMLElement|null>(null)
  const [palette,setPalette]=useState<'commands'|'search'>()
  const select=(id:string)=>{create(undefined);edit(d=>open(d,id))}
  const createExample=()=>edit(d=>{
    const sample=example(parent)
    d.items.push(sample)
    d.workspace.folded=d.workspace.folded?.filter(id=>id!==parent)
    open(d,sample.id)
  })
  const toggleTheme=()=>edit(d=>d.workspace.light=!d.workspace.light)
  const menus:Menus={
    文件:[
      {name:'新建宏',run:()=>create('macro'),shortcut:'Ctrl+N'},
      {name:'新建文件夹',run:()=>create('folder')},
      {name:'导入导出与备份',run:()=>select(archive.id)},
      {name:'打开示例宏',run:createExample},
      ...(item?[{name:'关闭当前标签',run:()=>edit(d=>close(d,item.id)),shortcut:'Ctrl+W'}]:[])
    ],
    编辑:[{name:'全局搜索',run:()=>setPalette('search'),shortcut:'Ctrl+K'},
      {name:'命令面板',run:()=>setPalette('commands'),shortcut:'Ctrl+Shift+P'}],
    视图:[
      {name:'左侧导航',checked:ws?.left!==false,run:()=>edit(d=>d.workspace.left=ws?.left===false)},
      {name:'右侧属性',checked:ws?.right!==false,run:()=>edit(d=>d.workspace.right=ws?.right===false)},
      {name:'显示自动化',checked:ws?.showMacros!==false,run:()=>edit(d=>d.workspace.showMacros=ws?.showMacros===false)},
      {name:ws?.light?'切换深色主题':'切换浅色主题',run:toggleTheme}
    ],
    运行:[{name:'停止全部并暂停触发',shortcut:'Ctrl+Alt+End',run:()=>void invoke('emergency_stop').catch(e=>fail(String(e)))}]
  }
  useEffect(()=>{
    document.documentElement.dataset.theme=ws?.light?'light':'dark'
    function keys(e:KeyboardEvent){
      if(!e.ctrlKey||e.isComposing)return
      const key=e.key.toLowerCase()
      if(key==='k')setPalette('search')
      else if(key==='p'&&e.shiftKey)setPalette('commands')
      else if(key==='n')create('macro')
      else if(key==='w'&&item)edit(d=>close(d,item.id))
      else return
      e.preventDefault()
    }
    window.addEventListener('keydown',keys)
    return ()=>window.removeEventListener('keydown',keys)
  },[ws?.light,item?.id])
  function list(folder:string|null,depth:number):React.ReactNode{
    return doc?.items.filter(i=>i.parent===folder&&(i.kind==='folder'||ws?.showMacros!==false)).map(i=>{
      const folded=ws?.folded?.includes(i.id)
      return <div key={i.id}><div className={'tree '+(item===i?'active':'')} style={{paddingLeft:depth*14}}>
        {i.kind==='folder'?<button aria-label="展开或折叠" onClick={()=>edit(d=>{
          const ids=d.workspace.folded??[]
          d.workspace.folded=folded?ids.filter(x=>x!==i.id):[...ids,i.id]
        })}>{folded?<ChevronRight/>:<ChevronDown/>}</button>:<span className="indent"/>}
        <button className="grow" onClick={()=>select(i.id)}>{i.kind==='folder'?<Folder/>:<Zap/>}<span>{i.name}</span></button>
      </div>{i.kind==='folder'&&!folded&&list(i.id,depth+1)}</div>
    })
  }
  return <>
    <header data-tauri-drag-region>
      <button title="导航栏" onClick={()=>edit(d=>d.workspace.left=ws?.left===false)}><PanelLeft/></button>
      {doc&&<><NavHistory doc={doc} select={select}/><Bar menus={menus}/></>}
      <div className="drag" data-tauri-drag-region/>
      {emergency&&!emergency.available&&<em>急停快捷键不可用，自动触发已停用</em>}
      {emergency?.error&&<em>{emergency.error}</em>}
      {emergency?.paused&&<button style={{width:'auto'}} onClick={()=>invoke('resume_triggers').catch(e=>fail(String(e)))}>恢复自动触发</button>}
      <button style={{width:'auto'}} title="停止所有运行 · Ctrl + Alt + End" onClick={()=>invoke('emergency_stop').catch(e=>fail(String(e)))}>急停</button>
      <button title="最小化" onClick={()=>win.minimize()}><Minus/></button>
      <button title="最大化或还原" onClick={()=>win.toggleMaximize()}><Square/></button>
      <button className="quit" title="关闭" onClick={()=>win.close()}><X/></button>
    </header>
    {message&&<div role="status" className="row">{message}<button onClick={()=>notify('')}>知道了</button></div>}
    {failure&&<div role="alert">{failure} {doc&&<button onClick={()=>flush()}>重试保存</button>}</div>}
    {doc&&palette&&<Palette key={palette} doc={doc} select={select} close={()=>setPalette(undefined)} commands={palette==='commands'} menus={menus}/>}
    {doc&&ws&&<main>
      {ws.left!==false&&<><nav style={{width:ws.leftWidth}}>
        <div className="row"><h2><Rabbit/>若梦兔</h2><button title="全局搜索" onClick={()=>setPalette('search')}><Search/></button></div>
        <button onClick={()=>create('macro')}><Plus/>新建宏</button>
        <button onClick={()=>select(toolsPage.id)}>工具</button>
        <button onClick={()=>select(manager.id)}>触发管理</button>
        <button onClick={()=>showQuick('island').catch(e=>fail(String(e)))}>灵动岛</button>
        <RunCenter doc={doc} select={select}/>
        <div className="row muted"><button onClick={()=>select(root.id)}>我的内容</button><button title="新建文件夹" onClick={()=>create('folder')}><FolderPlus/></button></div>
        <div className="scroll">{list(null,0)}</div>
        <button onClick={()=>select(preferences.id)}>设置</button>
        <button className="theme" onClick={toggleTheme}>{ws.light?<Moon/>:<Sun/>}{ws.light?'深色主题':'浅色主题'}</button>
      </nav><Divider side="left" save={w=>edit(d=>d.workspace.leftWidth=w)}/></>}
      <section>
        <div className="tabs">
          <div className="strip">{ws.tabs.map(id=>{
            const it=id===preferences.id?preferences:id===toolsPage.id?toolsPage:id===archive.id?archive:id===manager.id?manager:id===root.id?root:doc.items.find(i=>i.id===id)
            return it&&<div className={'tab '+(item===it?'active':'')} key={id}>
              <button onClick={()=>select(id)}>{it.kind==='folder'?<Folder/>:<Zap/>}{it.name}</button>
              <button title="关闭标签" onClick={()=>edit(d=>close(d,id))}><X/></button>
            </div>
          })}</div>
          <button title="新建宏" onClick={()=>create('macro')}><Plus/></button>
          <button title="属性栏" onClick={()=>edit(d=>d.workspace.right=ws.right===false)}><PanelRight/></button>
        </div>
        {creating&&<form key={creating} onSubmit={e=>{
          e.preventDefault()
          const name=String(new FormData(e.currentTarget).get('name')).trim()
          if(!name)return
          const id=crypto.randomUUID()
          edit(d=>{
            d.items.push({name,id,parent,kind:creating,steps:[]})
            d.workspace.folded=d.workspace.folded?.filter(f=>f!==parent)
            open(d,id)
          })
          create(undefined)
        }}>
          <label>{doc.items.find(i=>i.id===parent)?.name??'我的内容'} /</label>
          <input name="name" autoFocus required maxLength={100} placeholder={creating==='folder'?'文件夹名称':'宏名称'} onKeyDown={e=>{if(e.key==='Escape')create(undefined)}}/>
          <button className="primary"><Check/>创建</button><button type="button" onClick={()=>create(undefined)}>取消</button>
        </form>}
        {!item&&!creating&&<div className="welcome">
          <Rabbit size={36}/><h1>若梦兔工作台</h1>
          <div className="actions"><button className="primary" onClick={()=>create('macro')}><Plus/>新建宏</button>
          <button onClick={()=>create('folder')}><FolderPlus/>新建文件夹</button></div>
          <button onClick={()=>select(archive.id)}>导入方案或恢复备份</button>
          <button className="sample" onClick={createExample}><Zap/>打开示例宏</button>
          {ws.recentlyOpened?.some(id=>doc.items.some(it=>it.id===id))&&<h3>最近打开</h3>}
          {ws.recentlyOpened?.map(id=>doc.items.find(i=>i.id===id)).filter(Boolean).slice(0,4).map(it=><button key={it!.id} onClick={()=>select(it!.id)}>{it!.name}</button>)}
        </div>}
        {item===preferences&&<div className="settings scroll">
          <h3>外观与导航</h3>
          <div className="actions"><button onClick={toggleTheme}>{ws.light?'切换深色':'切换浅色'}</button>
          <button onClick={()=>edit(d=>d.workspace.showMacros=ws.showMacros===false)}>{ws.showMacros===false?'显示自动化':'仅显示文件夹'}</button></div>
          <h3>运行保护</h3>
          <span>全局急停 Ctrl + Alt + End · {emergency?.available?'已注册':'不可用'}</span>
          <button onClick={()=>select(manager.id)}>管理触发与占用</button>
          <h3>录制</h3>
          <label>已绑定窗口时优先使用<select value={doc.recording?.surface?'surface':'target'} onChange={e=>edit(d=>{(d.recording??={}).surface=e.target.value==='surface'})}>
            <option value="target">前台目标窗口</option><option value="surface">编辑器采集区</option>
          </select></label>
          <label>合并间隔<select value={mergeInterval(doc.recording?.spacing)} onChange={e=>edit(d=>{(d.recording??={}).spacing=+e.target.value})}>
            {intervals.map(n=><option key={n} value={n}>{n} ms</option>)}
          </select></label>
          <button aria-pressed={doc.recording?.track===true} onClick={()=>edit(d=>{(d.recording??={}).track=!d.recording?.track})}>{doc.recording?.track?'默认保留鼠标轨迹':'默认省略鼠标轨迹'}</button>
          <small>每次开始前单独选择操作键及手柄。修改默认值仅影响下一次录制。</small>
          <h3>数据与诊断</h3>
          <div className="actions"><button onClick={()=>select(archive.id)}>导入导出与备份</button><button onClick={()=>select(toolsPage.id)}>打开诊断工具</button></div>
          <h3>默认运行设置</h3>
          <RunSettings item={{...root,...doc.defaults}} doc={doc} change={apply=>edit(d=>{
            const temp={...root,...d.defaults};apply(temp)
            const {id,name,kind,parent,steps,...values}=temp
            d.defaults=values
          })}/>
        </div>}
        {item===manager&&<>
          <div className="row"><h3>触发管理</h3>
            <button onClick={()=>invoke(emergency?.paused?'resume_triggers':'pause_triggers').catch(e=>fail(String(e)))}>{emergency?.paused?'恢复自动触发':'暂停自动触发'}</button>
          </div>
          <Triggers save={async()=>await flush()?revision.current:null} doc={doc} edit={edit} sidebar={ws.right===false?null:sidebar}/>
        </>}
        {item===toolsPage&&<Tools/>}
        {item===archive&&<Transfer doc={doc} save={async()=>await flush()?revision.current:null} loaded={(data,rev)=>{revision.current=rev;current.current=saved.current=data;show(data)}}/>}
        {item!==preferences&&item!==toolsPage&&item!==archive&&item!==manager&&item?.kind==='folder'&&<Contents key={item.id} item={item} doc={doc} edit={edit} create={create} select={select} sidebar={ws.right===false?null:sidebar}/>}
        {item?.kind==='macro'&&<>
          <Macro doc={doc} edit={edit} reveal={()=>{if(ws.right===false)edit(d=>d.workspace.right=true)}} save={async()=>await flush()?revision.current:null} sidebar={sidebar} item={item} key={'editor'+item.id} selected={ws.selected} update={(steps,id,variables)=>edit(d=>{
            const macro=d.items.find(i=>i.id===item.id)!
            macro.steps=steps
            if(variables)macro.variables=variables
            d.workspace.selected=id
            if(id)(d.workspace.selections??={})[item.id]=id
            else if(d.workspace.selections)delete d.workspace.selections[item.id]
          })} change={action=>edit(d=>action(d.items.find(i=>i.id===item.id)!))}/>
        </>}
        <footer>{failure?'未保存':saving?'保存中…':'已保存'}{item?.kind==='macro'&&<span>{flatten(item.steps).length} 条指令</span>}</footer>
      </section>
      {item&&item!==preferences&&item!==toolsPage&&item!==archive&&ws.right!==false&&<><Divider side="right" save={w=>edit(d=>d.workspace.rightWidth=w)}/><aside style={{width:ws.rightWidth}} ref={setSidebar}>

      </aside></>}
    </main>}
  </>
}
createRoot(document.getElementById('root')!).render(win.label==='quick'?<Quick/>:<App/>)
