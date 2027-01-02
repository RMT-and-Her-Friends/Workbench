import {useEffect,useMemo,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {scheme,mergeScheme} from './scheme'
import type {Library} from './model'

type Preview={document:Library;token:string;images:number;history?:number}
export function Transfer({doc,save,loaded}:{doc:Library;save:()=>Promise<number|null>;loaded:(doc:Library,revision:number)=>void}){
  const [ids,select]=useState<string[]>([])
  const [backup,choose]=useState(false)
  const [history,include]=useState(false)
  const [preview,set]=useState<Preview>()
  const [enabled,enable]=useState(false)
  const [busy,wait]=useState(false)
  const [message,report]=useState('')
  useEffect(()=>{if(preview)return ()=>{void invoke('cancel_archive',{token:preview.token})}},[preview])
  const output=useMemo(()=>scheme(doc,ids),[doc,ids])
  const plan=useMemo(()=>preview&&!backup?mergeScheme(doc,preview.document,enabled):undefined,[doc,preview,backup,enabled])
  async function act(op:'export'|'preview'|'apply'){
    wait(true);report('')
    try{
      const revision=await save()
      if(revision==null)throw Error('请先保存工作区')
      if(op==='export'){
        const file=await invoke<string|null>('export_archive',{revision,scheme:backup?null:output.document,history})
        if(file)report('已保存到 '+file)
      }else if(op==='preview'){
        const p=await invoke<Preview|null>('preview_archive',{backup})
        if(p){set(p);enable(false)}
      }else if(preview){
        const result=await invoke<{document:Library;revision:number}>('apply_archive',{token:preview.token,revision,merged:plan?.merged})
        set(undefined);select([])
        loaded(result.document,result.revision)
        report(backup?'已恢复，自动触发已暂停':'已导入 '+preview.document.items.length+' 项')
      }
    }catch(e){report(String(e))}finally{wait(false)}
  }
  return <div className="scroll transfer">
    <div className="actions">{['分享方案','备份与恢复'].map((label,i)=><button key={label} disabled={busy} aria-pressed={backup===!!i} onClick={()=>{choose(!!i);set(undefined);report('')}}>{label}</button>)}</div>
    {message&&<p role="status">{message}</p>}
    {preview?<><h3>{backup?'恢复备份':'导入预览'} · {preview.document.items.length} 项</h3>
      <p>{preview.images} 张图片 · {preview.document.globals?.length??0} 个全局变量 {backup&&' · '+preview.history+' 条运行记录'}</p>
      {preview.document.items.map(it=><div key={it.id}>{it.name}</div>)}
      {plan?.notes.map((n,i)=><small key={i}>{n}</small>)}
      {plan?.missing.map((n,i)=><em key={i}>缺少依赖 {n}</em>)}
      {backup?<p>恢复会替换当前库、回收站、持久化值和运行历史，恢复后自动触发暂停。请先备份现有内容。</p>:
        <label><input type="checkbox" checked={enabled} onChange={e=>enable(e.target.checked)}/>允许导入副本按原有启用状态自动触发</label>}
      <div className="actions"><button disabled={busy||!!plan?.missing.length} className="primary" onClick={()=>act('apply')}>{backup?'确认替换当前库':'导入副本'}</button>
      <button disabled={busy} onClick={()=>set(undefined)}>取消</button></div></>:
    <>
      <div className="actions">
        <button disabled={busy} className="primary" onClick={()=>act('preview')}>{backup?'选择备份':'导入方案'}</button>
        <button disabled={busy||!backup&&!!output.missing.length} onClick={()=>act('export')}>{backup?'创建备份':'导出 '+output.document.items.length+' 项'}</button>
      </div>
      {backup?<><p>备份含工作区、设置、回收站、图片与持久化值。文件可能包含私人数据。</p>
        <label><input type="checkbox" checked={history} onChange={e=>include(e.target.checked)}/>包含运行历史</label></>:<>
        <p>留空导出整库。选中文件夹时包括子内容和依赖宏。排除本机文件和程序路径、窗口绑定、运行历史及变量运行值。</p>
        {output.missing.map(id=><em key={id}>缺少依赖 {id}</em>)}
        {doc.items.map(it=><label key={it.id}><input type="checkbox" checked={ids.includes(it.id)} onChange={e=>select(e.target.checked?[...ids,it.id]:ids.filter(k=>k!==it.id))}/>
          {doc.items.find(p=>p.id===it.parent)?.name} {it.parent?' / ':''}{it.name}</label>)}
      </>}
    </>}
  </div>
}
