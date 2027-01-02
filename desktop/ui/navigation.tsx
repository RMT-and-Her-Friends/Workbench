import {useEffect, useRef, useState} from 'react'
import {Check, ChevronLeft, ChevronRight, Command, Folder, Search, X, Zap} from 'lucide-react'
import type {Library} from './model'

type Action={name:string;run:()=>void;shortcut?:string;checked?:boolean}
export type Menus=Record<string,Action[]>
export function useDismissOutside(close?:()=>void){
  const panel=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    if(!close)return
    const outside=(e:Event)=>{if(!panel.current?.contains(e.target as Node))close()}
    document.addEventListener('pointerdown',outside)
    document.addEventListener('focusin',outside)
    return ()=>{
      document.removeEventListener('pointerdown',outside)
      document.removeEventListener('focusin',outside)
    }
  },[close])
  return panel
}
export function Bar({menus}:{menus:Menus}){
  const [active,set]=useState('')
  const bar=useDismissOutside(active?()=>set(''):undefined)
  return <div className="menubar" ref={bar}
    onKeyDown={e=>{if(e.key==='Escape')set('')}}>
    {Object.entries(menus).map(([title,actions])=><div key={title}>
      <button aria-expanded={title===active} onClick={()=>set(title===active?'':title)}
        onMouseEnter={()=>{if(active)set(title)}}>{title}</button>
      {title===active&&<div className="dropdown">
        {actions.map(action=><button key={action.name} onClick={()=>{set('');action.run()}}>
          {action.name}<small>{action.shortcut}</small>{action.checked&&<Check/>}
        </button>)}
      </div>}
    </div>)}
  </div>
}

export function Palette({doc,menus,close,select,commands}:{
  doc:Library;menus:Menus;close:()=>void;select:(id:string)=>void;commands:boolean
}){
  const [query,set]=useState(commands?'>':'')
  const [index,highlight]=useState(0)
  const input=useRef<HTMLInputElement>(null)
  const panel=useRef<HTMLDivElement>(null)
  useEffect(()=>{
    function outside(event:PointerEvent){
      if(!panel.current?.contains(event.target as Node))close()
    }
    document.addEventListener('pointerdown',outside)
    return ()=>document.removeEventListener('pointerdown',outside)
  },[close])
  const onlyCommands=query.startsWith('>')
  const needle=query.slice(onlyCommands?1:0).trim().toLowerCase()
  const recently=doc.workspace.recentlyOpened??[]
  const items=onlyCommands?[]:doc.items.map(i=>({
    name:i.name,hint:doc.items.find(p=>p.id===i.parent)?.name??'我的内容',
    icon:i.kind==='folder'?Folder:Zap,rank:recently.indexOf(i.id),run:()=>select(i.id)
  })).sort((a,b)=>(a.rank<0?Infinity:a.rank)-(b.rank<0?Infinity:b.rank))
  const actions=Object.values(menus).flat().map(a=>({name:a.name,hint:a.shortcut??'命令',icon:Command,run:a.run}))
  const options=[...items,...actions].filter(a=>(a.name+' '+a.hint).toLowerCase().includes(needle))
  function choose(n:number){if(options[n]){close();options[n].run()}}
  useEffect(()=>{
    input.current?.focus()
    document.getElementById('option-'+index)?.scrollIntoView({block:'nearest'})
  },[index])
  return <div className="palette" ref={panel}>
    <div className="row"><Search size={16}/>
      <input ref={input} value={query} placeholder="搜索内容，输入 > 查找命令" aria-label="全局搜索" onChange={e=>{set(e.target.value);highlight(0)}}
        onKeyDown={e=>{
          if(e.nativeEvent.isComposing)return
          if(e.key==='Escape')close()
          if(e.key==='Enter')choose(index)
          if(options.length&&['ArrowUp','ArrowDown'].includes(e.key)){
            e.preventDefault();highlight((index+options.length+(e.key==='ArrowUp'?-1:1))%options.length)
          }
        }}/><button title="关闭搜索" onClick={close}><X/></button></div>
    <div className="scroll">{options.map((a,i)=><button className={i===index?'active':''} key={i} id={'option-'+i} onClick={()=>choose(i)}>
      <a.icon/>{a.name}<small>{a.hint}</small>
    </button>)}{!options.length&&<p>未找到匹配内容</p>}</div>
  </div>
}

export function Divider({side,save}:{side:'left'|'right';save:(width:number)=>void}){
  const left=side==='left'
  function panel(el:HTMLElement){
    return (left?el.previousElementSibling:el.nextElementSibling) as HTMLElement
  }
  function constrain(width:number){return Math.max(left?175:220,Math.min(width,innerWidth*(left?.24:.32)))}
  return <div className="divider" role="separator" tabIndex={0} aria-orientation="vertical"
    aria-label={left?'导航宽度':'属性宽度'}
    onKeyDown={e=>{
      if(['ArrowLeft','ArrowRight'].includes(e.key)){
        save(constrain(panel(e.currentTarget).offsetWidth+(left=== (e.key==='ArrowRight')?12:-12)))
      }
    }}
    onPointerDown={e=>{e.preventDefault();e.currentTarget.setPointerCapture(e.pointerId)}}
    onPointerMove={e=>{
      if(e.currentTarget.hasPointerCapture(e.pointerId)){
        panel(e.currentTarget).style.width=constrain(left?e.clientX:innerWidth-e.clientX)+'px'
      }
    }}
    onPointerUp={e=>{
      if(e.currentTarget.hasPointerCapture(e.pointerId)){
        save(panel(e.currentTarget).offsetWidth)
        e.currentTarget.releasePointerCapture(e.pointerId)
      }
    }}/>
}

export function NavHistory({doc,select}:{doc:Library;select:(id:string)=>void}){
  const stack=useRef<string[]>([])
  const [position,set]=useState(-1)
  const active=doc.workspace.active
  useEffect(()=>{
    if(!active||stack.current[position]===active)return
    stack.current=stack.current.slice(0,position+1).filter(i=>doc.items.some(t=>i===t.id))
    stack.current.push(active)
    set(stack.current.length-1)
  },[active,position,doc.items])
  function jump(i:number){set(i);select(stack.current[i])}
  return <>
    <button title="后退" disabled={position<1} onClick={()=>jump(position-1)}><ChevronLeft/></button>
    <button title="前进" disabled={position+1>=stack.current.length} onClick={()=>jump(position+1)}><ChevronRight/></button>
  </>
}
