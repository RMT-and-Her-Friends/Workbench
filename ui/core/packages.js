import {newId} from '../model/groups.js'
import {config} from '../resources.js'
import {Failure,request,runtimeEvents} from '../protocol.js'
import {suspendRegistration} from './contributions.js'
import {h,button} from '../dom.js'

const limits = config.packages
const maxBytes = limits.sourceMiB*1024*1024
const maxHeader = limits.manifestKiB*1024
const readBinary = file=>new Promise((resolve,reject)=>{
  const reader = new FileReader()
  reader.onload = ()=>resolve(reader.result.split(',')[1])
  reader.onerror = ()=>reject(new Failure('packageInvalid'))
  reader.readAsDataURL(file)
})

async function readSelection(files,directory) {
  if (!files.length) throw new Failure('cancelled')
  if (files.length>limits.maxFiles+1 || files.reduce((n,file)=>n+file.size,0)>(directory?maxBytes:maxBytes*2)+maxHeader)
    throw new Failure('packageTooLarge')
  const upload=await request('upload.begin',{folder:directory})
  try {
    const chunk=config.runtime.uploadKiB*1024
    for (const file of files) {
      const name=directory?file.webkitRelativePath.split('/').slice(1).join('/'):'package.rmtpkg'
      for (let offset=0;offset<file.size || offset===0;offset+=chunk) {
        const data=file.size?await readBinary(file.slice(offset,offset+chunk)):''
        await request('upload.chunk',{upload,name,offset,data})
      }
    }
    const manifest=await request('upload.inspect',{upload})
    return {upload,manifest,source:directory?files[0].webkitRelativePath.split('/')[0]:files[0].name}
  } catch(error) {
    await request('upload.abort',{upload}).catch(()=>{})
    throw error
  }
}

export class Packages {
  items = new Map()
  status = {}
  saves = new Map()
  frozen = new Set()
  remount = new Set()
  statusRevision = 0
  constructor(app) {
    this.app = app
    const {scope,events,notices,context} = app
    const listen = (topic,fn)=>scope.listen(runtimeEvents,topic,e=>fn(e.detail))
    listen('recovery.failed',fault=>notices.report(fault))
    listen('registry.changed',data=>{
      if (data?.revision!==undefined && data.revision===this.registryRevision && !this.remount.size) return
      if (context.closing) return
      if (this.pending) this.again = true
      else this.refresh().catch(notices.report)
    })
    listen('runtime.progress',({revision,changes})=>{
      if (revision<=this.statusRevision) return
      if (revision!==this.statusRevision+1) return this.resync()
      this.statusRevision=revision
      for (const [id,tasks] of Object.entries(changes)) {
        if (this.status[id]) this.status[id].tasks=tasks
      }
      events.emit('packages')
    })
    listen('runtime.status',({revision,status})=>{
      if (revision<=this.statusRevision) return
      if (revision>this.statusRevision+1) this.resync()
      this.statusRevision=revision
      this.status=status
      events.emit('packages')
    })
    const freeze=(ids=[],transaction)=>{
      this.transaction=transaction
      this.frozen=new Set(ids)
      events.emit('freeze')
    }
    listen('window.freeze',({ids})=>freeze(ids))
    listen('window.resume',({transaction,stopped})=>{
      if (this.transaction && transaction!==this.transaction) return
      freeze()
      for (const id of stopped) this.remount.add(id)
    })
    listen('runtime.stopped',({id})=>events.emit('surfaceLost',id))
    listen('runtime.retry',({id})=>events.emit('reloadSurface',id))
    listen('runtime.crash',({id,reason})=>{
      notices.report(new Failure(reason,id))
      events.emit('surfaceLost',id)
    })
    listen('runtime.disconnected',()=>{
      freeze()
      this.registryRevision=undefined
      this.statusRevision=0
      const active = Object.keys(this.status)
      for (const id of active) this.remount.add(id)
      this.status = {}
      for (const id of active) events.emit('surfaceLost',id)
      if (active.length) notices.report(new Failure('disconnected'))
      events.emit('packages')
    })
    listen('task.unknown',({id})=>notices.report(new Failure('resultUnknown',id)))
    listen('task.finish',({id,state})=>notices.log(id,{key:'task.'+state}))
    listen('window.prepare',async({key,ids,transaction})=>{
      freeze(ids,transaction)
      let ok=false
      try {
        if (!this.dirty(ids).length) {
          await app.flush()
          ok=this.transaction===transaction && !this.dirty(ids).length
        }
      } catch (e) {notices.report(e)}
      request('window.answer',{key,ok}).catch(notices.report)
    })
    scope.own(events.on('preferencesCommitted',()=>{
      if (!app.capabilities.packagesPaused && [...this.items.values()].some(i=>i.off))
        request('settings.committed').catch(notices.report)
    }))
    listen('settings.committed',()=>{
      if (!context.closing && !app.prefs.writer.pending && !app.prefs.reloading)
        app.prefs.reload().catch(notices.report)
    })
  }
  resync() {
    if (this.app.context.closing) return
    if (this.pending) this.again=true
    else this.refresh().catch(this.app.notices.report)
  }
  invoke(item,method,extra) {
    if (this.frozen.has(item.manifest.id)) return Promise.reject(new Failure('stateBusy'))
    // Identity and package revision come from the package manager, never from callers.
    const payload={...extra,id:item.manifest.id,revision:item.revision}
    if (method==='command.execute') {
      const operationId=newId('op')
      return request(method,{...payload,operationId}).catch(async error=>{
        if (!['hostTimeout','disconnected','resultUnknown'].includes(error.code)) throw error
        const status=await request('task.query',{operationId}).catch(()=>null)
        if (status?.state==='running') return {taskId:operationId,operationId}
        if (status?.state==='completed') return {operationId,state:status.state}
        throw new Failure('resultUnknown',operationId)
      })
    }
    return request(method,payload)
  }
  pick(directory,expected) {
    const input = document.createElement('input')
    input.type = 'file'
    if (directory) input.webkitdirectory = true
    else input.accept = '.rmtpkg,application/zip'
    input.onchange = this.app.notices.guard(async()=>{
      const data = await readSelection(Array.from(input.files),directory)
      try {await this.install(data,expected)}
      finally {await request('upload.abort',{upload:data.upload}).catch(()=>{})}
    })
    input.click()
  }
  affected(id) {
    const ids=new Set([id])
    for (const key of ids) for (const item of this.items.values()) {
      if (item.enabled && item.manifest.requires?.some(r=>r.id===key)) ids.add(item.manifest.id)
    }
    return [...ids]
  }
  dirty(ids) {
    const {groups,surfaceStates,sources}=this.app
    return [...groups.views,...Object.entries(surfaceStates).map(([id,state])=>({id,state}))]
      .filter(t=>t.state?.dirty && sources.has(t.id) && (!ids || ids.includes(sources.get(t.id))))
  }
  confirmDirty(tabs=this.dirty()) {return this.app.snapshots.confirm(tabs)}
  async closeTabs(removing) {
    const dirty=removing.map(({group,id})=>group.tabs.find(t=>t.id===id)).filter(t=>t?.state?.dirty)
    if (await this.confirmDirty(dirty)) this.app.groups.removeMany(removing)
  }
  async confirmExit() {
    const {dialogs,t}=this.app
    const tasks=Object.values(this.status).reduce((n,v)=>n+Object.values(v.tasks || {}).filter(task=>!task.shared).length,0)
    if (tasks && !await dialogs.confirm('quit',t('packageTasks',{count:tasks}))) return false
    return this.confirmDirty()
  }
  async install({manifest,upload,source},expected) {
    const {t,dialogs,context} = this.app
    if (!manifest?.id || !upload) throw new Failure('packageInvalid')
    if (manifest.protocol!==config.extensionProtocol) throw new Failure('packageProtocol')
    const {id,version} = manifest
    const old = this.items.get(id)
    if (expected && expected!==old) throw new Failure('packageMismatch')
    if (context.closing || this.pending) throw new Failure('stateBusy')
    if (old) {
      const added=(manifest.permissions || []).filter(p=>!old.manifest.permissions?.includes(p))
      const description=[t('packageReplace',{id,old:old.manifest.version,version}),old.source+' → '+source,
        ...added.map(p=>'+ '+t('permission.'+p)),this.impact(id)].join('\n')
      if (!await dialogs.confirm('packageUpdate',description) || !await this.confirmDirty(this.dirty(this.affected(id)))) return
    }
    await this.write('install',old,{manifest,upload,source})
    this.app.layout.show('extensions')
    this.app.notices.info('packageInstalled',{id})
  }
  impact(id) {
    const ids=this.affected(id)
    const count=ids.reduce((n,k)=>n+Object.keys(this.status[k]?.tasks || {}).length,0)
    return [this.app.t('packageImpact',{ids:ids.join(', ')}),count && this.app.t('packageTasks',{count})].filter(Boolean).join('\n')
  }
  async authorize(item) {
    const {t,dialogs}=this.app
    const {id,version,permissions=[],runtime}=item.manifest
    const title=t('packagePermissions')
    const fields=permissions.map(key=>{
      const field=h('input')
      field.type='checkbox'
      field.checked=item.grants.includes(key)
      return [key,field,h('label','line',field,t('permission.'+key))]
    })
    const body=h('div','message',t(runtime?'packageTrust':'packageUiTrust',{id,version}),h('p','',item.source),
      runtime?h('small','',Object.keys(runtime.entries).join(' · ')):null,...fields.map(f=>f[2]))
    const ok=await dialogs.show('question',title,h('h3','',title),body,h('footer','',
      button(null,t('cancel'),()=>dialogs.finish(null),'quiet',true),
      button(null,t('confirm'),()=>dialogs.finish(true),'primary',true)))
    return ok ? fields.filter(f=>f[1].checked).map(f=>f[0]) : null
  }
  async change(action,item) {
    const {t,dialogs}=this.app
    const id = item.manifest.id
    let grants=[],clearStorage=false
    if (action==='enable'||action==='permissions') {
      grants=await this.authorize(item)
      if (!grants) return
    }
    const messages={remove:'packageRemoveHint',rollback:'packageRollback',disable:'packageDisable',stop:'packageStop',permissions:'packagePermissions',reload:'packageReload'}
    if (action==='remove' && !item.legacy) {
      const result=await dialogs.choose(t('packageRemove'),[t('packageRemoveHint',{id}),this.impact(id)].join('\n'),
        ['cancel','clearStorage','keepStorage'])
      if (!result) return
      clearStorage=result==='clearStorage'
      if (clearStorage && !await dialogs.confirm('clearStorage',t('clearStorageConfirm',{id}))) return
      if (!await this.confirmDirty(this.dirty(this.affected(id)))) return
    } else if (messages[action]) {
      if (!await dialogs.confirm('packageDetails',[t(messages[action],{id}),this.impact(id)].join('\n'))) return
      if (!await this.confirmDirty(this.dirty(this.affected(id)))) return
    }
    if (action==='stop'||action==='retry'||action==='reload') {
      if (action!=='retry') await this.invoke(item,'runtime.stop')
      if (action!=='stop') await this.invoke(item,'runtime.retry')
      return
    }
    return this.write(action,item,{grants,clearStorage})
  }
  write(action,old,data) {
    const id = old?.manifest.id ?? data.manifest.id
    if (old!==this.items.get(id)) throw new Failure('packageChanged')
    return this.sync('changePackage',{id,action,revision:old?.revision,...data})
  }
  refresh() {return this.sync('packages')}
  async sync(method,params) {
    const {context,events,notices} = this.app
    if (context.closing || this.pending) throw new Failure('stateBusy')
    const notify = () => {events.emit('packages');events.emit('context')}
    this.pending = request(method,params).then(result=>{
      if (!result || context.disposing) return
      for (const error of result.warnings) notices.report(error)
      if (result.registryRevision!==undefined) this.registryRevision=result.registryRevision
      if (result.status && result.statusRevision>=this.statusRevision) {
        this.status=result.status
        this.statusRevision=result.statusRevision
      }
      this.reconcile(result.items)
    })
    notify()
    try {await this.pending}
    finally {
      this.pending = undefined
      notify()
      if (this.again && !context.closing) {this.again=false;this.refresh().catch(notices.report)}
    }
  }
  reconcile(rows) {
    const {extensions,notices} = this.app
    const next = new Map(rows.map(item=>[item.manifest.id,item]))
    for (const [id,old] of this.items) {
      const item = next.get(id)
      if (old.revision===item?.revision && old.state!=='packageFailed' &&
          JSON.stringify(old.blocked)===JSON.stringify(item.blocked)) {
        next.set(id,old)
        if (this.remount.has(id) && old.off) this.app.events.emit('reloadSurface',id)
        continue
      }
      old.off?.(suspendRegistration)
    }
    this.remount.clear()
    this.items = next
    for (const [id,item] of next) {
      if (!item.enabled || item.blocked || item.off) continue
      if (this.app.capabilities.packagesPaused) {item.state='packagePaused';continue}
      try {
        item.state='packageEnabled'
        item.off=extensions.declare(item)
      } catch (error) {
        item.state='packageFailed'
        notices.report(new Failure(error.code || 'packageInvalid',id))
      }
    }
  }
}
