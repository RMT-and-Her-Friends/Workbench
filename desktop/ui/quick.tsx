import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {getCurrentWindow} from '@tauri-apps/api/window'
import {Pause,Play,Square,X} from 'lucide-react'
import type {Context,Item} from './model'
import {GuardEditor} from './conditions'
import type {Instance} from './history'

const modes={island:'灵动岛',wheel:'轮盘',panel:'浮窗'}
export function showQuick(mode:keyof typeof modes,folder=''){
  return invoke('show_quick',{mode,folder})
}
export function QuickSettings({doc,edit,item}:Context&{item:Item}){
  const [tab,go]=useState<'wheel'|'panel'|'mapping'>('wheel')
  const [error,fail]=useState('')
  const mapping=item.mapping??{enabled:false,from:'F6',to:'F'}
  function patch(update:Partial<typeof mapping>){edit(d=>d.items.find(i=>i.id===item.id)!.mapping={...mapping,...update})}
  return <div className="settings scroll">
    <div className="actions">
      <button aria-pressed={tab==='wheel'} onClick={()=>go('wheel')}>轮盘</button>
      <button aria-pressed={tab==='panel'} onClick={()=>go('panel')}>浮窗</button>
      <button aria-pressed={tab==='mapping'} onClick={()=>go('mapping')}>按键映射</button>
    </div>
    {error&&<em>{error}</em>}
    <GuardEditor node={item.quickGuards?.[tab]} change={guard=>edit(d=>{
      const f=d.items.find(i=>i.id===item.id)!
      ;(f.quickGuards??={})[tab]=guard
    })}/>
    {tab==='mapping'?<>
      {!item.target&&<small>在文件夹运行设置中绑定窗口后启用。仅目标在前台时接管原键。</small>}
      <label>原键<select value={mapping.from} onChange={e=>patch({from:e.target.value})}>{Array.from({length:12},(_,i)=><option key={i}>F{i+1}</option>)}</select></label>
      <label>映射到<select value={mapping.to} onChange={e=>patch({to:e.target.value})}>{[...'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789'].map(c=><option key={c}>{c}</option>)}</select></label>
      <button disabled={!item.target&&!mapping.enabled} onClick={()=>patch({enabled:!mapping.enabled})}>{mapping.enabled?'停用映射':'启用映射'}</button>
    </>:<>
      {doc.items.filter(i=>i.kind==='macro').map(m=>{
        const ids=item[tab]??[]
        const checked=ids.includes(m.id)
        return <button key={m.id} aria-pressed={checked} disabled={!checked&&tab==='wheel'&&ids.length>=8}
          onClick={()=>edit(d=>d.items.find(i=>i.id===item.id)![tab]=checked?ids.filter(x=>x!==m.id):[...ids,m.id])}>{checked?'✓':'＋'} {m.name}</button>
      })}
      <button className="primary" onClick={()=>showQuick(tab,item.id).catch(e=>fail(String(e)))}>打开{modes[tab]}</button>
    </>}
  </div>
}

type Info={mode:keyof typeof modes;name?:string;light?:boolean;buttons:{id:string;name:string;live?:Instance;enabled:boolean}[]}
export function Quick(){
  const [info,set]=useState<Info>()
  const [error,fail]=useState('')
  useEffect(()=>{
    let timer:number
    let alive=true
    async function load(){
      try{
        const data=await invoke<Info>('quick_state')
        document.documentElement.dataset.theme=data.light?'light':'dark'
        if(alive)set(data)
      }catch(e){fail(String(e))}finally{if(alive)timer=window.setTimeout(load,250)}
    }
    void load()
    return ()=>{alive=false;clearTimeout(timer)}
  },[])
  if(!info)return <small>{error}</small>
  const wheel=info.mode==='wheel'
  return <>
    <header data-tauri-drag-region><div className="drag" data-tauri-drag-region>{info.name} {modes[info.mode]}</div>
      <button title="关闭面板" onClick={()=>getCurrentWindow().close()}><X/></button></header>
    {info.mode==='island'&&<form className="actions" onSubmit={e=>{
      e.preventDefault()
      const input=e.currentTarget.querySelector('input')!
      void invoke<string[]>('send_phrase',{phrase:input.value}).then(results=>{
        fail(results.length?results.join(' · '):'没有命中已启用的规则')
        if(results.length)input.value=''
      }).catch(e=>fail(String(e)))
    }}><input aria-label="字串触发" placeholder="输入触发字串，按回车"/><button type="submit">触发</button></form>}
    {error&&<em>{error}</em>}
    <div className={wheel?'wheel':'scroll'}>
      {!info.buttons.length&&<small>{info.mode==='island'?'暂无运行实例':'尚未添加宏'}</small>}
      {info.buttons.map(({id,name,enabled,live},i)=>{
        const angle=2*Math.PI*i/info.buttons.length
        const position=wheel?{left:50+34*Math.sin(angle)+'%',top:50-36*Math.cos(angle)+'%'}:undefined
        return <div key={id} className="row" style={position}>
          {live?<><span>{name} {live.current?.path}</span>
            {!wheel&&<button title={live.manual?'恢复':'暂停'} onClick={()=>invoke('pause_macro',{run:live.run,paused:!live.manual}).catch(e=>fail(String(e)))}>{live.manual?<Play/>:<Pause/>}</button>}
            <button title="停止实例" onClick={()=>invoke('stop_macro',{run:live.run}).catch(e=>fail(String(e)))}><Square/></button></>:
            <button disabled={!enabled} title={enabled?name:'已停用或暂停触发'} onClick={async()=>{
              fail('')
              try{const result=await invoke<{details:{error?:string}}>('quick_start',{id});fail(result.details.error??'')}catch(e){fail(String(e))}
            }}><Play/>{name}</button>}
        </div>
      })}
    </div>
  </>
}
