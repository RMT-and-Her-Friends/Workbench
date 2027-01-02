import {useRef,useState} from 'react'
import {createPortal} from 'react-dom'
import {complete,inputType,invalid,type Step,type Variable} from './model'

export function Parameter({step,note,vars,apply,undo,finish}:{step:Step;note:boolean;vars:Variable[];apply:(text:string)=>void;undo:()=>void;finish:()=>void}){
  const input=useRef<HTMLInputElement>(null)
  const [anchor,place]=useState<DOMRect>()
  const [index,choose]=useState(0)
  const text=note?step.note??'':step.value
  const options=anchor&&!note?complete(text,inputType(step,vars),vars):[]
  const selected=Math.min(index,options.length-1)
  function accept(value:string){
    apply(value)
    place(undefined)
    requestAnimationFrame(()=>input.current?.setSelectionRange(value.length,value.length))
  }
  return <>
    <input ref={input} aria-label={note?'备注':'指令参数'} aria-invalid={!note&&invalid(step)} value={text}
      onClick={e=>e.stopPropagation()}
      onChange={e=>{
        place(e.currentTarget.selectionStart===e.currentTarget.value.length?e.currentTarget.getBoundingClientRect():undefined)
        choose(0);apply(e.currentTarget.value)
      }}
      onBlur={()=>{place(undefined);finish()}}
      onKeyDown={e=>{
        if(e.nativeEvent.isComposing)return
        if(options.length&&['ArrowDown','ArrowUp','Tab','Enter','Escape'].includes(e.key)){
          e.preventDefault();e.stopPropagation()
          if(e.key==='Escape')place(undefined)
          else if(e.key==='Tab'||e.key==='Enter')accept(options[selected])
          else choose((selected+(e.key==='ArrowDown'?1:-1)+options.length)%options.length)
          return
        }
        if(e.key==='Escape')undo()
        if(['Enter','Escape'].includes(e.key))e.currentTarget.blur()
      }}/>
    {anchor&&options.length>0&&createPortal(<div className="suggest" role="listbox"
      style={{left:Math.max(6,Math.min(innerWidth-292,anchor.left)),...(anchor.bottom+200>innerHeight?{bottom:innerHeight-anchor.top}:{top:anchor.bottom})}}>
      {options.map((v,i)=><button key={v} role="option" aria-selected={selected===i}
        ref={el=>{if(el&&selected===i)el.scrollIntoView({block:'nearest'})}}
        onMouseDown={e=>{e.preventDefault();e.stopPropagation();accept(v)}}>{v}</button>)}
    </div>,document.body)}
  </>
}
