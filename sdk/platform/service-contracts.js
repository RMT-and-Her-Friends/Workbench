// Client-side transport hints and event routing follow the same published
// endpoint. Only the host grants access and determines the installed pair.
export function declaration(runtime,id){
  if(!Object.hasOwn(runtime?.provides??{},id))return
  if(!runtime.channels)return runtime
  if(Object.hasOwn(runtime.channels,id))return runtime.channels[id]
}

const services=new Map()
export function updateServiceContracts(plugins){
  services.clear()
  for(const {enabled,stamp,activationId,runtimeService:provider} of plugins){
    if(!enabled||!provider)continue
    for(const [id,version] of Object.entries(provider.provides)){
      const entry=declaration(provider,id)
      if(!entry)continue
      if(!services.has(id))services.set(id,[])
      services.get(id).push({...entry.contract,version,stamp,activationId})
    }
  }
}

function resolve(service,{version,expectedProvider,expectedActivation}={}){
  const candidates=services.get(service)?.filter(p=>
    (version===undefined||version===p.version)&&
    (expectedProvider===undefined?!p.publisher:expectedProvider===p.stamp)&&
    (expectedActivation===undefined||expectedActivation===p.activationId))
  return candidates?.length===1?candidates[0]:undefined
}

export const hasServiceContract=name=>!!resolve(name)

export function serviceContract(service,operation,request){
  const rules=resolve(service,request)?.operations
  const policy=rules&&Object.hasOwn(rules,operation)?rules[operation]:undefined
  return {write:policy?.write===true,timeout:policy?.timeout}
}

export function canSubscribe(service,version,grants=[],expectedProvider,expectedActivation,reference){
  const provider=resolve(service,{version,expectedProvider,expectedActivation})
  if(!provider)return false
  if(reference===null&&provider.publisher)return false
  if(reference&&(provider.publisher!==reference.publisher||provider.contractId!==reference.contractId))return false
  return !provider.requires||provider.requires.every(scope=>grants.includes(scope))
}
