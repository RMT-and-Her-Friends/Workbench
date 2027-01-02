import {SystemFields,systems} from './system'
import {useState} from 'react'
import {Plus, Trash2} from 'lucide-react'
import type {Alternate,Item,Step,LoopMode} from './model'

const modes:Record<LoopMode,string>={times:'次数循环',forever:'无限循环',while:'满足条件时循环',until:'直到条件满足'}
export function summary(step:Step){
  return step.kind==='loop'?modes[step.mode??'times']:undefined
}

const operators=['==','!=','>=','<=','>','<']
type Comparison={left:string;op:string;right:string}
function parse(text:string){
  const parts=text.trim().replace(/^=/,'').split(/\s*(&&|\|\|)\s*/)
  const join=parts[1]??'&&'
  const clauses:Comparison[]=[]
  for(const [i,part] of parts.entries()){
    if(i%2){if(part!==join)return;continue}
    const m=part.match(/^([^<>=!&|]*)\s*(==|!=|<=|>=|<|>)\s*([^<>=!&|]*)$/)
    if(!m)return
    clauses.push({left:m[1].trim(),op:m[2],right:m[3].trim()})
  }
  return {clauses,join}
}

import {GuardEditor} from './conditions'
function Condition({part,onChange}:{part:Step|Alternate;onChange:(patch:{value?:string;invert?:boolean;guard?:Step['guard']})=>void}){
  return <>
    {!part.guard&&<Expression part={part} onChange={onChange}/>}
    {part.guard&&part.invert&&<button onClick={()=>onChange({invert:false})}>已反转整体结果 · 取消</button>}
    <GuardEditor node={part.guard} expression={part.value} change={guard=>onChange({guard})}/>
  </>
}
function Expression({part,onChange}:{part:Step|Alternate;onChange:(patch:{value?:string;invert?:boolean})=>void}){
  const [raw,switchRaw]=useState(false)
  const parsed=parse(part.value)
  function replace(clauses:Comparison[],join:string){
    onChange({value:'='+clauses.map(c=>[c.left,c.op,c.right].join(' ')).join(' '+join+' ')})
  }
  return <div className="condition">
    <div className="row">
      <button disabled={!parsed} onClick={()=>switchRaw(!raw)}>{raw||!parsed?'可视化':'表达式'}</button>
      {part.kind!=='loop'&&<button aria-pressed={!!part.invert} onClick={()=>onChange({invert:!part.invert})}>{part.invert?'已反转':'反转结果'}</button>}
    </div>
    {raw||!parsed?<><input aria-label="条件表达式" value={part.value} onChange={e=>onChange({value:e.target.value})}/>
      {!parsed&&<small>暂时无法无损转换，保留表达式</small>}</>:<>
      <select aria-label="组合方式" value={parsed.join} onChange={e=>replace(parsed.clauses,e.target.value)}>
        <option value="&&">全部满足</option><option value="||">任一满足</option>
      </select>
      {parsed.clauses.map((c,index)=>{
        const update=(change:Partial<Comparison>)=>replace(parsed.clauses.map((v,i)=>i===index?{...v,...change}:v),parsed.join)
        return <div key={index} className="comparison">
          <input aria-label="左侧值" value={c.left} onChange={e=>update({left:e.target.value})}/>
          <select aria-label="比较" value={c.op} onChange={e=>update({op:e.target.value})}>{operators.map(op=><option key={op}>{op}</option>)}</select>
          <input aria-label="右侧值" value={c.right} onChange={e=>update({right:e.target.value})}/>
          {parsed.clauses.length>1&&<button title="移除条件" onClick={()=>replace(parsed.clauses.filter((_,i)=>i!==index),parsed.join)}><Trash2/></button>}
        </div>
      })}
      <button onClick={()=>replace([...parsed.clauses,{left:'0',op:'==',right:'0'}],parsed.join)}><Plus/>添加条件</button>
    </>}
  </div>
}

export function FlowFields({step,item,change,field}:{step:Step;item:Item;change:(edit:(step:Step)=>void)=>void;field:React.ReactNode}){
  if(systems.includes(step.kind))return <SystemFields item={item} step={step} field={field} change={change}/>
  const mode=step.mode??'times'
  const conditional=step.kind==='if'||(step.kind==='loop'&&(mode==='while'||mode==='until'))
  const branches=step.alternates??[]
  function add(kind:'elif'|'else'){
    change(s=>{
      const list=s.alternates??=[]
      const at=list.at(-1)?.kind==='else'?list.length-1:list.length
      list.splice(at,0,{id:crypto.randomUUID(),kind,value:kind==='elif'?'=1 == 1':'',children:[]})
    })
  }
  return <>
    {step.kind==='loop'&&<select aria-label="循环模式" value={mode} onChange={e=>{
      const next=e.target.value as LoopMode
      change(s=>{
        const values=s.loopValues??={}
        values[mode]=s.value
        const guards=s.loopGuards??={}
        guards[mode]=s.guard; s.guard=guards[next];delete guards[next]
        s.mode=next
        s.value=values[next]??({times:'3',forever:'',while:'=$当前轮次 <= 3',until:'=$当前轮次 >= 3'})[next]
      })
    }}>{Object.entries(modes).map(([value,name])=><option key={value} value={value}>{name}</option>)}</select>}
    {step.kind==='set'&&<select aria-label="写入变量" value={step.variable??''} onChange={e=>change(s=>s.variable=e.target.value)}>
      <option value="">请选择变量</option>
      {item.variables?.map((v,i)=><option key={i} value={v.name}>{v.name}</option>)}
    </select>}
    {step.kind==='pad'?<>
      <label>模拟按键<select value={step.value} onChange={e=>change(s=>s.value=e.target.value)}>
        {['A','B','X','Y','LB','RB','LS','RS','Start','Back','Up','Down','Left','Right'].map(k=><option key={k} value={'Pad.'+k}>{k}</option>)}
      </select></label>
      <label>按住时长（毫秒）<input value={step.duration??'25'} onChange={e=>change(s=>s.duration=e.target.value)}/></label>
      <small>使用 ViGEmBus 模拟 Xbox 360 手柄。绑定窗口必须位于前台，其他监听手柄的应用也可能收到输入。</small>
    </>:conditional?<Condition key={step.id+mode} part={step} onChange={p=>change(s=>Object.assign(s,p))}/>:
      !['continue','break'].includes(step.kind)&&mode!=='forever'&&<label>
        {({press:'按键',click:'客户区坐标',move:'客户区坐标',drag:'起点坐标',scroll:'客户区坐标',text:'单行文字',chord:'组合键',wait:'等待时间（毫秒）',loop:'循环次数',group:'分组名称',set:'写入值'} as Record<string,string>)[step.kind]}
        {field}</label>}
    {['click','move','drag','scroll','text','press','chord'].includes(step.kind)&&<>
      {step.kind==='press'&&<label>按键动作<select value={step.keyMode??'tap'} onChange={e=>change(s=>{s.keyMode=e.target.value as Step['keyMode'];if(s.keyMode!=='tap')s.foreground=false})}>
        <option value="tap">按下后松开</option><option value="down">按住</option><option value="up">松开本实例按住的键</option>
      </select></label>}
      {step.kind==='drag'&&<label>终点坐标<input value={step.end??''} onChange={e=>change(s=>s.end=e.target.value)}/></label>}
      {['click','drag'].includes(step.kind)&&<label>鼠标键<select value={step.button??'left'} onChange={e=>change(s=>s.button=e.target.value)}>
        <option value="left">左键</option><option value="right">右键</option><option value="middle">中键</option></select></label>}
      {['click','press','chord','drag'].includes(step.kind)&&(!step.keyMode||step.keyMode==='tap')&&<label>持续时间（毫秒）<input value={step.duration??(step.kind==='drag'?'300':'25')} onChange={e=>change(s=>s.duration=e.target.value)}/></label>}
      {step.kind==='scroll'&&<><label>格数<input value={step.delta??'1'} onChange={e=>change(s=>s.delta=e.target.value)}/></label>
        <select aria-label="滚轮方向" value={step.horizontal?'x':'y'} onChange={e=>change(s=>s.horizontal=e.target.value==='x')}>
          <option value="y">垂直 · 正数向上</option><option value="x">水平 · 正数向右</option></select></>}
      <label>输入方式<select disabled={step.kind==='chord'||step.keyMode==='down'||step.keyMode==='up'} value={step.foreground?'front':'back'} onChange={e=>change(s=>s.foreground=e.target.value==='front')}>
        <option value="back">后台窗口消息</option><option value="front">前台模拟输入</option></select></label>
    </>}
    {step.kind==='if'&&<>
      {branches.map((b,i)=><div key={b.id}>
        <div className="row"><h3>{b.kind==='elif'?'否则如果':'否则'}</h3>
          <button title="移除分支" onClick={()=>change(s=>s.alternates!.splice(i,1))}><Trash2/></button></div>
        {b.kind==='elif'&&<Condition part={b} onChange={p=>change(s=>Object.assign(s.alternates![i],p))}/>}
      </div>)}
      <div className="actions"><button onClick={()=>add('elif')}>＋ 否则如果</button>
        {!branches.some(b=>b.kind==='else')&&<button onClick={()=>add('else')}>＋ 否则</button>}
      </div>
    </>}
  </>
}
