import {h,icon} from '../../sdk/core.js'
import {binding,numberIssue,parseLiteral} from './fields.js'

const operators={eq:'等于',ne:'不等于',gt:'大于',ge:'大于等于',lt:'小于',le:'小于等于',
  contains:'包含',matches:'正则匹配',exists:'存在',missing:'不存在'}
export const unary=term=>['exists','missing'].includes(term.op)
export const terms=n=>[n,...(Array.isArray(n.extra)?n.extra:[])]
export const draftKey=i=>i?'right.'+i:'right'
const validLimit=n=>Number.isInteger(n)&&n>=1&&n<=100000
export function predicateIssue(n){
  if(n.kind==='while'&&(n.drafts?.maxIterations!==undefined||!validLimit(n.maxIterations)))
    return '循环次数上限应为 1 至 100000 的整数'
  if(n.join!==undefined&&!['all','any'].includes(n.join))return '请选择条件关系'
  if(n.extra!==undefined&&(!Array.isArray(n.extra)||n.extra.length>=64))return '每个判断最多 64 项条件'
  for(const [i,term] of terms(n).entries()){
    if(!term||!Object.hasOwn(operators,term.op)||!Object.hasOwn(term,'right'))return '比较条件不完整'
    if(typeof term.left!=='string'||term.left.split('.').some(s=>!s.trim()))return '请填写要判断的变量'
    if(unary(term))continue
    if(n.drafts?.[draftKey(i)])return numberIssue
    if(binding(term.right)){
      if(term.right.$var.split('.').some(s=>!s.trim()))return '请填写比较值的变量路径'
    }else if(term.op==='matches'&&(typeof term.right!=='string'||!term.right||[...term.right].length>1024)){
      return '正则表达式应为 1 至 1024 个字符'
    }
  }
  return ''
}
export function predicateSummary(n,summary){
  return terms(n).map(t=>[t.left,operators[t.op],unary(t)?'':summary(t.right)].join(' ').trim())
    .join(n.join==='any'?' 或 ':' 且 ').slice(0,180)
}

export function conditionEditor(n,changed){
  const box=h('div','mc-conditions'),suggest=h('datalist')
  suggest.id='mc-options-'+n.id
  function draft(i,value){
    const key=typeof i==='number'?draftKey(i):i
    if(value!==undefined)n.drafts={...n.drafts,[key]:value}
    else if(n.drafts){
      delete n.drafts[key]
      if(!Object.keys(n.drafts).length)delete n.drafts
    }
  }
  function update(){render();changed()}
  function render(){
    const rows=terms(n)
    const add=h('button','',icon('plus'),'添加条件')
    add.dataset.role='condition-add'
    add.disabled=rows.length>=64
    add.onclick=()=>{
      n.extra??=[]
      n.extra.push({left:'',op:'eq',right:true})
      update()
      box.querySelectorAll('[data-role=macro-condition-left]').item(rows.length)?.focus()
    }
    const bar=h('div','mc-condition-actions',add)
    if(rows.length>1){
      const join=h('select')
      join.dataset.role='condition-join'
      join.ariaLabel='条件关系'
      join.add(new Option('满足全部（且）','all'))
      join.add(new Option('满足任一（或）','any'))
      join.value=n.join??'all'
      join.onchange=join.oninput=()=>{n.join=join.value;changed()}
      bar.prepend(join)
    }
    box.replaceChildren(suggest)
    rows.forEach((term,i)=>{
      const left=h('input'),op=h('select'),right=h('input')
      left.dataset.role='macro-condition-left'
      left.value=term.left
      left.placeholder='变量路径，如 参数.次数'
      left.setAttribute('list',suggest.id)
      left.oninput=()=>{term.left=left.value.trim();changed()}
      op.dataset.role='condition-op'
      for(const [key,label] of Object.entries(operators))op.add(new Option(label,key))
      op.value=term.op
      op.onchange=op.oninput=()=>{
        if(op.value===term.op)return
        term.op=op.value
        if(unary(term)){term.right=null;draft(i)}
        else if(term.op==='matches'){
          draft(i)
          if(!binding(term.right)&&typeof term.right!=='string')term.right=''
        }
        update()
      }
      const row=h('div','mc-if',h('label','','变量或字段',left),h('label','','比较方式',op))
      if(!unary(term)){
        const bound=binding(term.right)
        const toggle=h('button','mf-bind',icon('code'))
        toggle.dataset.role='condition-bind'
        toggle.setAttribute('aria-pressed',String(bound))
        toggle.ariaLabel=toggle.title=bound?'改用固定值':'绑定变量'
        toggle.onclick=()=>{term.right=bound?'':{$var:''};draft(i);update()}
        right.dataset.role='macro-condition-right'
        if(bound)right.setAttribute('list',suggest.id)
        right.placeholder=bound?'变量路径':term.op==='matches'?'正则表达式':'true、数字或文本'
        right.value=bound?term.right.$var:n.drafts?.[draftKey(i)]??(term.op==='matches'?term.right:JSON.stringify(term.right))
        right.oninput=()=>{
          if(bound)term.right={$var:right.value.trim()}
          else if(term.op==='matches')term.right=right.value
          else{
            const parsed=parseLiteral(right.value)
            draft(i,parsed.error?right.value:undefined)
            if(!parsed.error)term.right=parsed.value
          }
          changed()
        }
        row.append(h('div','mc-compare',h('label','','比较值',right),toggle))
      }else row.append(h('span'))
      if(rows.length>1){
        const remove=h('button','mf-bind',icon('trash'))
        remove.dataset.role='condition-remove'
        remove.title=remove.ariaLabel='删除条件'
        remove.onclick=()=>{
          if(i===0){
            const {left,op,right}=n.extra.shift()
            Object.assign(n,{left,op,right})
          }
          else n.extra.splice(i-1,1)
          for(let k=i;k<rows.length;k++)draft(k,n.drafts?.[draftKey(k+1)])
          if(!n.extra.length){delete n.extra;delete n.join}
          update()
        }
        row.append(remove)
      }
      box.append(row)
    })
    box.append(bar)
    if(n.kind==='while'){
      const limit=h('input')
      limit.inputMode='numeric'
      limit.dataset.role='while-limit'
      limit.value=n.drafts?.maxIterations??n.maxIterations??''
      limit.placeholder='1 至 100000'
      limit.oninput=()=>{
        const value=limit.value.trim()
        if(/^\d+$/.test(value)&&validLimit(Number(value))){
          n.maxIterations=Number(value)
          draft('maxIterations')
        }else draft('maxIterations',limit.value)
        changed()
      }
      box.append(h('label','mc-output','循环次数上限',limit,h('small','','达到上限后条件仍成立则报错')))
    }
  }
  render()
  return box
}
