import {invoke} from '@tauri-apps/api/core'
import {useEffect,useState} from 'react'

export type Instruction={id:string;label:string;section:string;aliases:string;help:string;input:'image';output:'text'|'number'|'boolean'}
type Catalog={entries:Record<string,Instruction>;errors:string[]}

export function useInstructions(visible=true){
  const [data,set]=useState<Catalog>({entries:{},errors:[]})
  useEffect(()=>{
    if(!visible)return
    let live=true
    const refresh=()=>invoke<Catalog>('instruction_catalog')
      .then(result=>{if(live)set(result)})
      .catch(e=>{if(live)set({entries:{},errors:[String(e)]})})
    void refresh()
    window.addEventListener('focus',refresh)
    return ()=>{live=false;window.removeEventListener('focus',refresh)}
  },[visible])
  return {entries:Object.values(data.entries),errors:data.errors}
}
