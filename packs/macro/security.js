import {request,features} from './bridge.js'
import {h} from '../../sdk/core.js'

export function trustPanel(state,monitor){
  return {
    title:'宏信任',
    hint:'自建宏和已确认导入的宏可直接运行。撤销信任会停止相关运行和触发器。',
    empty:'还没有宏。新建或导入后可在这里管理。',
    async rows({current,button,change}){
      if(!await state.persist())throw new Error(state.error)
      const revision=state.revision
      const data=await request('macro.permissions',{revision})
      if(!current())return
      monitor(data.triggers)
      const rows=data.rows.map(row=>{
        const action=(op,label)=>button('permission-'+op,label,()=>change(row,op,revision))
        const line=h('div','access-buttons')
        if(!features.editTrust)line.append(h('small','','当前宏服务仅支持查看'))
        else if(row.blocked)line.append(action('unblock','解除禁止'))
        else{
          if(row.needsTrust)line.append(action('trust','信任'))
          if(row.trusted)line.append(action('revoke','撤销信任'))
          line.append(action('deny','禁止'))
        }
        const label=row.blocked?'已禁止':row.inherited?(row.needsTrust?'沿用手动授权 · 自动触发未授权':'沿用旧授权'):row.needsTrust&&row.trusted?'包含未信任的子宏':row.trusted?'已信任':'未信任'
        const el=h('section','',h('strong','',h('bdi','',row.name)),h('small','',row.source+' · '+label),
          row.problem&&!row.blocked?h('p','access-error',row.problem):null,line)
        el.dataset.macroId=el.dataset.itemId=row.id
        return el
      })
      return rows
    },
    async apply(row,op,revision,active){
      if(!features.editTrust)throw Error('当前宏服务仅支持查看。')
      const params={macroId:row.id,revision,op}
      if(op==='trust'){
        const {ticket}=await request('macro.permission',params)
        if(!active())return
        params.ticket=ticket
      }
      const data=await request('macro.permission',params)
      monitor(data.triggers)
    }
  }
}
