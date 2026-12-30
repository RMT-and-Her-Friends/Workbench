import {h} from '../../sdk/core.js'
import {detail} from '../../sdk/workspace.js'
import {catalogSkills,checkSelection,isAuto,selectForTurn} from './skill-selection.js'

function explanation(guide) {
  const parts=[guide.description]
  if(guide.missing.length)parts.push('缺少'+guide.missing.join('、'))
  if(guide.limited.length)parts.push('部分受限，缺少'+guide.limited.join('、'))
  return parts.join(' · ')
}

// One picker per workspace activation. Description queries from an older
// catalog or tool selection never publish into the active draft.
export function skillPicker(provider,composer,hints,refresh) {
  let current,epoch=0,index=catalogSkills([],[]),loading=false,failure=''
  let visible,expanded=false
  const supported=provider.skillOperations.includes('generate')
  function invalidate(){
    epoch++
    current=undefined
    loading=false
    expanded=false
    visible=undefined
  }
  function update(names) {
    if(!supported)return
    const tools=names.filter(name=>!isAuto(name))
    const scope=JSON.stringify(tools)
    if(scope===current)return
    current=scope
    const query=++epoch
    loading=true
    failure=''
    Promise.all([false,true].map(automatic=>provider.skills('generate',{tools,automatic}))).then(([all,auto])=>{
      if(epoch===query)index=catalogSkills(all,auto)
    },error=>{
      if(epoch===query){
        failure='技能目录暂不可用。'+detail(error)
        index=catalogSkills([],[])
      }
    }).finally(()=>{
      if(epoch!==query)return
      loading=false
      const items=[...index.automatic].map(([name,guide])=>({
        name,group:'skill',plugin:guide.source.plugin,title:guide.command,guide,
        blocked:!guide.modes.includes('automatic'),description:explanation(guide)
      }))
      refresh(items)
    })
  }

  function selection(prefs,kind,names) {
    if(kind==='ask'){
      if(prefs.paused?.length)throw Error('有技能已暂停，请先核对变化。')
      if(loading&&(prefs.manual?.length||prefs.enabled&&prefs.names.some(isAuto)))
        throw Error('正在核对技能的可用范围，请稍后再发送。')
    }
    return selectForTurn(kind,names,prefs.manual??[],index)
  }

  function render(prefs,busy) {
    if(!supported)return
    if(visible!==prefs)expanded=false
    visible=prefs
    const manual=prefs.manual??=[]
    const paused=prefs.paused??=[]
    if(!loading) {
      for(const g of prefs.automatic??[]){
        const reason=checkSelection(g,index,'automatic')
        if(reason&&!paused.some(row=>row.guide.context===g.context))paused.push({guide:g,reason})
      }
      prefs.automatic=prefs.names.map(name=>index.automatic.get(name)).filter(Boolean)
    }
    const action=(name,run,disabled=false)=>{
      const button=h('button','',name)
      button.disabled=busy||disabled
      button.onclick=()=>{
        if(visible!==prefs||button.disabled)return
        run()
        render(prefs,busy)
        composer.focus()
      }
      return button
    }
    const rows=paused.map(({guide,reason},i)=>h('div','skill-choice',
      h('span','','自动选择已暂停 · '+guide.command+' · '+reason),
      action('移除',()=>paused.splice(i,1))))
    manual.forEach((guide,i)=>{
      const issue=loading?'核对中':checkSelection(guide,index,'manual')
      const label=h('span','',guide.command+(issue?' · '+issue:''))
      label.title=explanation(guide)
      const move=to=>manual.splice(to,0,...manual.splice(i,1))
      rows.push(h('div','skill-choice',label,
        action('上移',()=>move(i-1),i===0),action('下移',()=>move(i+1),i===manual.length-1),
        action('移除',()=>manual.splice(i,1))))
    })
    const query=/^\/\S*$/.test(composer.value)?composer.value.slice(1).toLowerCase():null
    const canAdd=[...index.byId.values()].some(g=>g.manual&&!manual.some(m=>m.id===g.id))
    if(query===null&&!busy&&(expanded||canAdd&&composer.value.trim()))
      rows.push(action(expanded?'收起技能':manual.length?'再选技能':'选择本轮技能',()=>{expanded=!expanded}))
    if((query!==null||expanded)&&!busy){
      if(failure)rows.push(h('small','',failure))
      for(const g of index.byId.values()){
        if(!g.manual||manual.some(m=>m.id===g.id))continue
        if(query&&![g.command,g.description].some(s=>s.toLowerCase().includes(query)))continue
        const button=action(g.command,()=>{
          manual.push(g)
          expanded=false
          if(query!==null){
            composer.value=manual.map(row=>row.command).join(' ')+' '
            composer.dispatchEvent(new Event('input'))
          }
        },loading||!g.modes.includes('manual'))
        button.replaceChildren(h('span','',g.command),h('span','',explanation(g)))
        button.dataset.skill=g.command
        button.title=explanation(g)
        rows.push(button)
      }
    }
    hints.replaceChildren(...rows)
  }
  return {update,render,selection,invalidate,get loading(){return loading}}
}
