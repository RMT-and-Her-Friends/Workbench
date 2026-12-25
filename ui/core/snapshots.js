import {config} from '../resources.js'
import {Failure,request} from '../protocol.js'
import {DeferredWrite} from './services.js'

const size = value=>new TextEncoder().encode(JSON.stringify(value)).length
const limit = config.runtime

// Layout owns positions. This window owns the draft and last acknowledged
// revision for each (package, schema, contribution, instance).
export class Snapshots {
  constructor(app,owners={}) {
    this.app=app
    this.owners=owners || {}
    this.writer=new DeferredWrite(config.timing.persist,()=>request('snapshots',this.owners),
      e=>app.notices.report(e),state=>app.events.emit('writeState',{source:'snapshots',state}))
    app.scope.own(()=>this.writer.cancel())
  }
  bind(owner,id,tab) {
    const manifest=this.app.packages.items.get(owner)?.manifest
    const version=manifest?.snapshotVersion ?? manifest?.version ?? 'local'
    const key=JSON.stringify([version,id,tab?.instance || 'view'])
    const bank=this.owners[owner] ??= {}
    const previous=tab ? tab.state : this.app.surfaceStates[id]
    if (!bank[key]) {
      // Legacy snapshots had no key. A split copies state into its own slot.
      const compatible=previous && (!previous.owner || (previous.owner===owner && previous.version===version))
      const seed=compatible ? structuredClone(previous) : {}
      bank[key]={...seed,id,owner,version,revision:seed.revision || 0}
      if (seed.data!==undefined) this.writer.schedule()
    }
    return bank[key]
  }
  update(state,patch) {
    const revision=(state.revision || 0)+1
    const original={...state}
    Object.assign(state,patch,{revision})
    if (size(this.owners[state.owner])>limit.snapshotOwnerKiB*1024 ||
        size(this.owners)>limit.snapshotTotalKiB*1024) {
      for (const k of Object.keys(state)) delete state[k]
      Object.assign(state,original)
      throw new Failure('snapshotQuota',state.owner)
    }
    this.writer.schedule()
    return revision
  }
  write(state,data,dirty) {
    if (this.app.context.closing || this.app.packages.frozen.has(state.owner)) throw new Failure('stateBusy')
    // A clean record needs a single copy. Preserve that value on first edit.
    const saved=dirty ? (state.dirty?state.saved:state.data) : undefined
    this.update(state,{data,dirty,saved})
  }
  async confirm(tabs) {
    if (!tabs.length) return true
    const {dialogs,t,packages}=this.app
    const targets=tabs.map(({id,state})=>({id,state,revision:state.revision,data:structuredClone(state.data)}))
    const decision=await dialogs.choose(t('packageDirty'),targets.map(v=>t(v.id)).join('\n'),['cancel','discardChanges','saveChanges'])
    if (!decision) return false
    const check=()=>{
      if (targets.some(v=>v.state.revision!==v.revision)) throw new Failure('packageDirty')
    }
    check()
    if (decision==='saveChanges') {
      for (const {id,state,data,revision} of targets) {
        const save=packages.saves.get(state)
        if (save) await save(data,revision)
        else {
          const item=packages.items.get(state.owner)
          const def=[...item?.manifest.pages||[],...item?.manifest.views||[]].find(d=>d.id===id)
          if (def?.backend) {
            const {surface}=await packages.invoke(item,'surface.open',{view:id,data})
            try {await packages.invoke(item,'surface.save',{view:id,surface,data,snapshotRevision:revision})}
            finally {await request('surface.close',{surface})}
          } else if (!def) throw new Failure('extensionMissing',id)
        }
        check()
      }
    }
    if (packages.dirty().some(v=>!targets.some(target=>target.state===v.state)) && this.app.context.confirming)
      throw new Failure('packageDirty')
    const before=targets.map(({state})=>({...state}))
    try {
      for (const target of targets) {
        const state=target.state
        target.revision=this.update(state,{data:decision==='saveChanges'?target.data:state.saved,dirty:false,saved:undefined})
      }
      await this.writer.flush()
      check()
    } catch(error) {
      targets.forEach(({state,revision},i)=>{
        if (state.revision===revision) Object.assign(state,before[i])
      })
      this.writer.schedule()
      throw error
    }
    return true
  }
}
