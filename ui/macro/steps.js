import {h,icon} from '../dom.js'
import {tool} from '../ai/controls.js'
import {defaults,fields,suggestions,validateArgs} from './fields.js'
import {macroSidebar} from './sidebar.js'

export const button=(role,label,action,glyph)=>{
  const b=h('button','',glyph?icon(glyph):null,label)
  b.type='button'
  if(role)b.dataset.role=role
  b.onclick=action
  return b
}
export function dialog(title,...contents){
  const d=document.querySelector('#macro-pop')
  const heading=h('h2','',title)
  heading.id='mc-heading'
  d.replaceChildren(h('div','dialog-title',heading,tool('close','关闭',()=>d.close())),...contents)
  d.showModal()
  return d
}
const identity=s=>JSON.stringify([s.plugin,s.server,s.rawName])
const lookup=new Map(),categories=new Map()
export const macroTools=()=>[...categories.values()].flat()
const groupNames={basic:'基础工具',input:'键鼠输入',vision:'图像识别',desktop:'窗口与取色',ocr:'文字识别',files:'文件',terminal:'终端'}
const symbols=new Set(['macro','folder','tools','code','scan','image-search','keyboard','screen','clock','layers','idea','pen','branch','search','clip'])
const symbol=s=>s?.kind==='if'?'branch':symbols.has(s?.macro?.icon)?s.macro.icon:
  s?.rawName==='wait'?'clock':({input:'keyboard',desktop:'screen',basic:'tools',vision:'image-search',ocr:'scan',files:'folder',terminal:'code'})[s?.group]||'layers'
export function setCatalog({tools,plugins}){
  lookup.clear()
  categories.clear()
  for(const label of Object.values(groupNames))categories.set(label,[])
  const names=new Map(plugins.map(p=>[p.name,p.displayName]))
  for(const spec of tools){
    if(!spec.plugin || !spec.rawName || spec.group==='skill' || spec.group==='conversation') continue
    // Keep old steps editable. Only explicit contributions go into the picker.
    lookup.set(identity(spec),spec)
    if(!spec.macro)continue
    const category=spec.macro.category
    const label=typeof category==='string'&&category.trim()?category:
      groupNames[spec.group]||names.get(spec.plugin)||spec.plugin
    if(!categories.has(label))categories.set(label,[])
    categories.get(label).push(spec)
  }
}
const get=step=>lookup.get(identity(step))
const condition=spec=>{
  const c=spec?.macro?.condition
  return typeof c?.field==='string' && c.field && ['string','boolean','number'].includes(typeof c.equals)?c:null
}
function check(step,spec){
  if(step.kind==='if')return step.left?.trim()?'':'请填写要判断的变量'
  if(!spec)return '工具不可用，请检查插件是否已启用'
  if(spec.blocked)return '此工具已被禁止，请检查插件授权'
  if(step.definition && step.definition!==spec.definition)return '工具定义已变更，请核对参数'
  if(step.saveAs && /[.\u0000-\u001f]/.test(step.saveAs))return '变量名不能包含点号或控制字符'
  return validateArgs(step,spec)
}
export function validate(nodes){
  for(const n of nodes){
    if(n.disabled)continue
    const msg=check(n,get(n))
    if(msg)return {node:n,msg}
    if(n.kind==='if'){
      const bad=validate(n.then)||validate(n.else)
      if(bad)return bad
    }
  }
}
const summary=v=>v?.$window|| (v?.$var?'$'+v.$var:typeof v==='object'?JSON.stringify(v):String(v))
function describe(n){
  if(n.kind==='if')return [n.left,ops[n.op],summary(n.right)].join(' ')
  const args=n.args
  if(n.server==='basic'&&n.rawName==='wait'&&args.milliseconds!=null)return summary(args.milliseconds)+' ms'
  if(n.plugin==='rmt-input'){
    const location=args.x!=null&&args.y!=null?'('+summary(args.x)+', '+summary(args.y)+')':''
    const mode=args.mode==='background'?'后台':args.mode==='foreground'?'前台':''
    const target=args.window_id?summary(args.window_id):args.mode==='foreground'?'当前窗口':''
    return [mode,args.key&&summary(args.key),args.text&&summary(args.text),location,target].filter(Boolean).join(' · ')
  }
  if(n.plugin==='rmt-vision'&&n.rawName==='find_image'){
    const file=typeof args.template_path==='string'?args.template_path.split(/[\\/]/).pop():''
    return [file,args.window_id&&summary(args.window_id),n.saveAs?'保存到 '+n.saveAs:''].filter(Boolean).join(' · ')
  }
  if(n.plugin==='rmt-basic'&&args.expression)return summary(args.expression)
  return Object.entries(args).filter(([,v])=>v!=null&&v!=='').slice(0,3).map(([,v])=>summary(v)).join(' · ').slice(0,120)
}
const ops={eq:'等于',ne:'不等于',gt:'大于',ge:'大于等于',lt:'小于',le:'小于等于'}
function conditionEditor(n,changed){
  const left=h('input'),right=h('input'),op=h('select'),suggest=h('datalist')
  left.dataset.role='macro-condition-left'
  right.dataset.role='macro-condition-right'
  left.value=n.left
  left.placeholder='变量名.字段，如 匹配.found'
  suggest.id='mc-options-'+n.id
  left.setAttribute('list',suggest.id)
  for(const [val,title] of Object.entries(ops))op.add(new Option(title,val))
  op.value=n.op
  right.value=JSON.stringify(n.right)
  right.placeholder='true、数字或文本'
  const update=()=>{
    n.left=left.value.trim()
    n.op=op.value
    try{n.right=JSON.parse(right.value)}catch{n.right=right.value}
    changed()
  }
  op.onchange=left.oninput=right.oninput=update
  return h('div','mc-if',h('label','','变量或字段',left),h('label','','比较方式',op),h('label','','比较值',right),suggest)
}
function output(n){
  const spec=get(n)
  return {name:n.saveAs,schema:spec?.outputSchema,condition:condition(spec)}
}
export function editor({uuid,change,render,pickers}){
  const opened=new Set()
  let drag
  const sidebar=macroSidebar({categories,symbol,output})
  function reveal(n){
    opened.add(n.id)
    render()
    const card=document.querySelector('[data-node-id="'+n.id+'"]')
    card?.scrollIntoView({block:'nearest'})
  }
  function fresh(node){
    node.id=uuid()
    if(node.kind==='if')[...node.then,...node.else].forEach(fresh)
  }
  function create(list,vars,s){
    let n
    const id=uuid()
    if(s.kind==='if'){
      const v=vars.at(-1)
      n={id,kind:'if',disabled:false,left:v?v.name+(v.condition?'.'+v.condition.field:''):'',op:'eq',right:v?.condition?.equals??true,then:[],else:[]}
    }else{
      let name=''
      if(condition(s)){
        name='匹配'
        let i=1
        while(vars.some(v=>v.name===name))name='匹配'+(++i)
      }
      n={id,kind:'tool',title:s.title||s.rawName,plugin:s.plugin,server:s.server,rawName:s.rawName,
        definition:s.definition,disabled:false,args:defaults(s),saveAs:name}
    }
    list.push(n)
    change()
    reveal(n)
  }
  function section(list,prior=[],prefix=''){
    const area=h('div','mc-list')
    const sources=prior.slice()
    const variables=()=>sources.filter(n=>n.saveAs&&!n.disabled).map(output)
    const insert=spec=>create(list,variables(),spec)
    if(!prefix)sidebar.bind(insert,list)
    const add=button(prefix?'macro-branch-add':'macro-add','添加动作',()=>sidebar.pick(insert,prefix),'plus')
    if(!prefix&&!list.length)area.append(h('div','mc-empty',icon('layers'),h('h3','','添加第一个动作'),h('p','','从已启用的工具中选择，按步骤顺序执行。')))
    for(const [index,n] of list.entries()){
      const group=h('div','mc-group'),spec=get(n),branch=n.kind==='if'
      const title=branch?'条件判断':spec?.title||n.title||n.rawName
      const head=h('div','mc-head')
      const tag=h('span','mc-summary'),warning=h('span','mc-warning')
      const toggle=button('macro-expand',h('strong','',title),()=>{
        if(opened.has(n.id))opened.delete(n.id)
        else opened.add(n.id)
        render()
      },symbol(branch?n:spec))
      toggle.ariaExpanded=String(opened.has(n.id))
      const order=prefix+(index+1)
      const seq=h('span','mc-seq',order)
      const card=h('div','mc-card',head)
      card.dataset.nodeId=n.id
      card.dataset.action=n.rawName||'if'
      card.classList.toggle('mc-disabled',!!n.disabled)
      const update=()=>{
        const error=check(n,spec)
        tag.textContent=n.disabled?'已禁用':describe(n)
        tag.title=tag.textContent
        warning.textContent=error&&!n.disabled?error:''
        warning.title=warning.textContent
        card.classList.toggle('has-issue',!!warning.textContent)
      }
      const edit=()=>{update();change()}
      update()
      toggle.append(tag,warning,icon('down'))
      const move=(list2,to)=>{
        if(list===list2 && index===to)return
        list.splice(index,1)
        list2.splice(to,0,n)
        change()
        render()
      }
      const controls=h('div','mc-actions')
      const action=(name,text,run,disabled=false)=>{
        const b=tool(name,text,run)
        b.disabled=disabled
        controls.append(b)
      }
      action('up','上移',()=>move(list,index-1),index===0)
      action('down','下移',()=>move(list,index+1),index===list.length-1)
      action('copy','复制步骤',()=>{
        const clone=structuredClone(n)
        fresh(clone)
        list.splice(index+1,0,clone)
        change();render()
      })
      action(n.disabled?'check':'disable',n.disabled?'启用步骤':'禁用步骤',()=>{n.disabled=!n.disabled;change();render()})
      action('trash','删除步骤',()=>{list.splice(index,1);change();render()})
      const grip=h('span','mc-grip',icon('grip'))
      grip.title='拖动调整顺序'
      grip.draggable=true
      grip.ondragstart=e=>{
        drag={n,group,list,index,move}
        e.dataTransfer.effectAllowed='move'
        e.dataTransfer.setData('text/plain',n.id)
      }
      grip.ondragend=()=>{drag=null;area.querySelectorAll('.mc-over').forEach(el=>el.classList.remove('mc-over'))}
      head.append(grip,seq,toggle,controls)
      group.append(card)
      if(opened.has(n.id)){
        const body=h('div','mc-body')
        card.append(body)
        // The user may rename an earlier output while this card stays open.
        const before=sources.length
        body.addEventListener('focusin',e=>{
          const list=e.target.list
          if(!list)return
          const vars=sources.slice(0,before).filter(s=>s.saveAs&&!s.disabled).map(output)
          list.replaceChildren()
          for(const path of suggestions(vars))list.append(new Option(path,path))
        })
        if(branch)body.append(conditionEditor(n,edit))
        else if(spec){
          const data=fields(n,spec,edit,pickers)
          const save=h('input')
          save.dataset.role='macro-variable'
          save.placeholder='可选，填写变量名'
          save.value=n.saveAs||''
          save.oninput=()=>{n.saveAs=save.value.trim();edit();sidebar.refreshVariables()}
          const row=h('label','mc-output','保存结果到',save,h('small','',spec.plugin+' / '+spec.rawName))
          if(n.definition && n.definition!==spec.definition)body.append(button('','已核对参数，采用新定义',()=>{n.definition=spec.definition;change();render()}))
          body.append(data,row)
        } else body.append(h('p','',n.plugin+' / '+n.rawName+' · 原参数已保留'),h('pre','',JSON.stringify(n.args,null,2)))
      }
      if(branch){
        for(const [key,label] of [['then','满足条件'],['else','否则']]){
          const sub=section(n[key],sources,order+(key==='then'?'.A':'.B'))
          group.append(h('div','mc-branch',h('div','mc-caption',label),sub))
        }
      }
      if(!branch)sources.push(n)
      area.append(group)
    }
    area.append(add)
    // Accept only an in-process drag and never insert a branch into itself.
    for(const [i,child] of [...area.children].filter(el=>el.classList.contains('mc-group')||el===add).entries()){
      const target=child===add?child:child.firstElementChild
      target.ondragover=e=>{
        if(!drag||drag.group.contains(target))return
        e.preventDefault()
        target.classList.add('mc-over')
      }
      target.ondragleave=e=>{if(!target.contains(e.relatedTarget))target.classList.remove('mc-over')}
      target.ondrop=e=>{
        e.preventDefault()
        target.classList.remove('mc-over')
        if(!drag||drag.group.contains(target))return
        drag.move(list,i)
        drag=null
      }
    }
    return area
  }
  return {section,reveal,sidebar,reset:()=>{opened.clear();sidebar.reset()}}
}
