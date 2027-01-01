// Describe public declarations only. Registration, binding and execution stay with the host.
const object=x=>x!==null&&typeof x==='object'&&!Array.isArray(x)
const name=x=>typeof x==='string'&&/^[\w-]{1,64}$/.test(x)
const scope=x=>typeof x==='string'&&x.length<=128&&x.split('.').every(name)
function expect(valid,field){
  if(!valid)throw Error('plugin.json '+field+' · 请核对服务契约声明')
}
function list(items,field,valid=scope){
  expect(Array.isArray(items)&&items.every(valid)&&new Set(items).size===items.length,field)
  return items
}
function scopes(items,field){
  expect(list(items,field).length>0&&items.length<=64,field)
  return items
}
function reference(value,field){
  const {publisher,contractId}=value??{}
  expect(typeof publisher==='string'&&publisher.length<=128&&
    publisher.split('.').every(part=>/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(part)),field+'.publisher')
  expect(typeof contractId==='string'&&/^[\w./-]{1,128}$/.test(contractId),field+'.contractId')
  return {publisher,contractId}
}

export function contracts({frontend:f,runtimeService:s,requires}){
  const provides=[],needs=[]
  function bindings(){
    expect(requires?.capabilities?.includes('services.bindings.v1'),'requires.capabilities services.bindings.v1')
  }
  if(f?.serviceContracts!==undefined){
    bindings()
    const field='frontend.serviceContracts'
    expect(object(f.serviceContracts)&&Object.keys(f.serviceContracts).length>0&&Object.keys(f.serviceContracts).length<=64,field)
    for(const [id,value] of Object.entries(f.serviceContracts)){
      const version=f.requiresServices?.[id]??f.uses?.[id]
      expect(name(id)&&Number.isSafeInteger(version)&&object(value)&&Object.keys(value).length===2,field+'.'+id)
      const operations=list(f.requiredOperations?.[id]??[],'frontend.requiredOperations.'+id,name)
      const permissions=list(f.servicePermissions?.[id]??[],'frontend.servicePermissions.'+id)
      needs.push({id,version,...reference(value,field+'.'+id),operations,permissions})
    }
  }
  for(const [id,version] of Object.entries(s?.provides??{})){
    const contract=s.channels?.[id]?.contract??s.contract
    if(contract?.publisher===undefined)continue
    bindings()
    const field='runtimeService.contract'
    expect(name(id),'runtimeService.provides')
    const ref=reference(contract,field)
    const required=scopes(contract.requires,field+'.requires')
    expect(object(contract.operations)&&Object.keys(contract.operations).length>0&&
      Object.keys(contract.operations).length<=512,field+'.operations')
    const operations=Object.entries(contract.operations).map(([op,rule])=>{
      const key=field+'.operations.'+op
      expect(name(op)&&object(rule)&&!Object.hasOwn(rule,'runAuthority')&&
        (rule.optional===undefined||typeof rule.optional==='boolean'),key)
      const permissions=Object.hasOwn(rule,'requires')?scopes(rule.requires,key+'.requires'):required
      return {name:op,permissions}
    })
    provides.push({id,version,...ref,operations})
  }
  return {provides,needs}
}

export function matches(provider,need){
  if(provider.id!==need.id||provider.version!==need.version||
     provider.publisher!==need.publisher||provider.contractId!==need.contractId)return false
  const allowed=provider.operations.filter(op=>op.permissions.every(p=>need.permissions.includes(p)))
  return allowed.length>0&&need.operations.every(name=>allowed.some(op=>op.name===name))
}
