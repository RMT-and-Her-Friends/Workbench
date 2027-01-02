import {GuardEditor} from './conditions'
import type {Step,Item} from './model'
import {catalog} from './catalog'
export const systems:string[]=["time","keyState","windowInfo","windowExists","focusWindow","moveWindow","resizeWindow","readClipboard","writeClipboard","transform","textLength","openFile","launchApp","notify","waitCondition","waitWindow","waitScreen","waitClipboard","waitKey"]
const parameters:Record<string,string>={keyState:'按键',waitKey:'按键',waitCondition:'条件表达式',moveWindow:'屏幕坐标 x,y',resizeWindow:'外框宽,高',transform:'文本',textLength:'文本',writeClipboard:'文本',notify:'消息',openFile:'本地文档路径',launchApp:'本地 exe 路径'}
export const outputs:Record<string,string>={keyState:'boolean',windowExists:'boolean',windowInfo:'region',time:'number',transform:'text',textLength:'number',readClipboard:'text'}
export function SystemFields({step,item,change,field}:{step:Step;item:Item;change:(edit:(step:Step)=>void)=>void;field:React.ReactNode}){
  const k=step.kind
  return <>
    <small>{catalog[k].help}</small>
    {k==='waitCondition'&&<GuardEditor node={step.guard} expression={step.value} change={guard=>change(s=>s.guard=guard)}/>}
    {parameters[k]&&!step.guard&&<label>{parameters[k]}{field}</label>}
    {k==='transform'&&<>
      <select aria-label="处理方式" value={step.operation??'trim'} onChange={e=>change(s=>s.operation=e.target.value)}>
        <option value="trim">去首尾空格</option><option value="upper">转大写</option><option value="lower">转小写</option><option value="replace">替换</option>
      </select>
      {step.operation==='replace'&&<>
        <label>查找<input value={step.pattern??''} onChange={e=>change(s=>s.pattern=e.target.value)}/></label>
        <label>替换为<input value={step.replacement??''} onChange={e=>change(s=>s.replacement=e.target.value)}/></label>
      </>}
    </>}
    {outputs[k]&&<label>结果保存到<select value={step.variable??''} onChange={e=>change(s=>s.variable=e.target.value)}>
      <option value="">请选择变量</option>
      {item.variables?.filter(v=>(v.type??'number')===outputs[k]).map(v=><option key={v.name}>{v.name}</option>)}
    </select></label>}
    {k.startsWith('wait')&&<>
      {['waitCondition','waitKey','waitWindow'].includes(k)&&<button aria-pressed={!!step.invert} onClick={()=>change(s=>s.invert=!s.invert)}>反转条件</button>}
      <label>超时（毫秒）<input value={step.timeout??'5000'} onChange={e=>change(s=>s.timeout=e.target.value)}/></label>
      <button aria-pressed={!!step.ignoreTimeout} onClick={()=>change(s=>s.ignoreTimeout=!s.ignoreTimeout)}>超时后继续</button>
    </>}
  </>
}
export function inlineSystem(step:Step){return !!parameters[step.kind]}
