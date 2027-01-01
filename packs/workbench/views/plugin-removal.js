// Package lifetime follows installed declarations, including disabled channels.
// Never treat another candidate for a bound contract as the selected provider.
export function offersService(scope,need){
  return scope?.offers.some(entry=>entry.service===need.service&&entry.version===need.version&&
    entry.publisher===need.publisher&&entry.contractId===need.contractId)
}

function references(client,provider){
  if(client.name===provider.name)return false
  const scope=provider.installedScope
  return client.installedScope.needs.some(need=>{
    if(need.publisher){
      return need.selected?.plugin===provider.name&&need.selected.stamp===provider.stamp&&offersService(scope,need)
    }
    return offersService(scope,need)||!need.native&&scope.uiProvides?.[need.service]===need.version
  })
}

const identity=({name,stamp,version,enabled,bundled})=>({name,stamp,version,enabled,bundled})
const complete=plugins=>plugins.every(p=>p.installedScope&&!p.installedScope.unavailable)
const users=(plugins,p)=>plugins.filter(client=>references(client,p)).map(identity)

export function removalPlan(plugins,target){
  const current=plugins.find(p=>p.name===target.name)
  if(!current||current.stamp!==target.stamp||current.enabled||current.bundled)
    throw Error('安装修订或启用状态已变化，请刷新后再卸载。')
  if(!complete(plugins))return {unknown:true,consumers:[],dependencies:[]}
  const others=plugins.filter(p=>p!==current)
  return {
    consumers:users(others,current),
    dependencies:others.filter(p=>references(current,p)).map(p=>({...identity(p),users:users(others,p)}))
  }
}

// A later refresh can introduce a new consumer or replace the provider.
export function idleAfter(plugins,plan){
  if(!complete(plugins))return []
  return plugins.filter(p=>!p.bundled&&plan.dependencies.some(d=>
    !d.users.length&&d.name===p.name&&d.stamp===p.stamp)&&!users(plugins,p).length)
}

export function readyToRemove(impact){
  return !!impact&&!impact.running.length&&!impact.services.some(s=>s.drain||s.calls||s.tasks.length)
}
