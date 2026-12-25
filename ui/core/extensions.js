import {mountSurface} from './surfaces.js'
import {config} from '../resources.js'
import {Failure} from '../protocol.js'
import {validateManifestItems} from './contributions.js'

// The native packer and installer use the same manifest validator.
// Only collisions with live shell registrations need window-local checks.
function settingsOf({id,settings=[]},prefs,replacing) {
  const fields=new Map()
  for (const def of settings) {
    const current=prefs.contributed.get(def.id)
    if (current && current.owner!==replacing) throw new Failure('invalid',def.id)
    fields.set(def.id,{...def,owner:id})
  }
  return fields
}

export function validatePackage(app,manifest,replacing) {
  if (manifest?.protocol!==config.extensionProtocol) throw new Failure('packageProtocol')
  if (!replacing && app.extensions.list().includes(manifest.id)) throw new Failure('invalid',manifest.id)
  validateManifestItems(app,manifest,replacing)
  return settingsOf(manifest,app.prefs,replacing)
}

export function createExtensions(app,contributions) {
  const records = new Map()
  const {prefs,events,context} = app
  function declare(item) {
    const manifest = item.manifest
    const settings=validatePackage(app,manifest)
    const {id,commands=[],pages=[],views=[]} = manifest
    const bind = def => ({...def,render:(root,scope)=>mountSurface(app,item,def,root,scope)})
    let detach
    for (const [key,def] of settings) prefs.contributed.set(key,def)
    try {
      if (commands.length || views.length || pages.length) detach = contributions.register(id,{
        commands:commands.map(def=>({...def,run:args=>app.packages.invoke(item,'command.execute',{command:def.id,args})})),
        pages:pages.map(bind),views:views.map(bind)
      })
    } catch (error) {
      for (const key of settings.keys()) prefs.contributed.delete(key)
      throw error
    }
    const dispose = mode => {
      if (!records.delete(id)) return
      detach?.(mode)
      for (const key of settings.keys()) prefs.contributed.delete(key)
      if (!context.disposing) {
        if (settings.size) events.emit('settingsSchema')
        events.emit('owners')
      }
    }
    records.set(id,dispose)
    if (settings.size) events.emit('settingsSchema')
    events.emit('owners')
    return dispose
  }
  app.scope.own(()=>{for (const dispose of [...records.values()]) dispose()})
  return Object.freeze({declare,list:()=>[...records.keys()],remove:id=>records.get(id)?.()})
}
