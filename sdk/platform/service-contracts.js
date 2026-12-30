// Transport settings come from the currently enabled provider. Never retain
// an old write policy after a provider is removed or a name becomes ambiguous.
const services=new Map()
export function updateServiceContracts(plugins){
  services.clear()
  for(const {enabled,stamp,activationId,runtimeService:provider} of plugins){
    if(!enabled||!provider)continue
    for(const id of Object.keys(provider.provides)){
      services.set(id,services.has(id)?null:{...provider.contract,version:provider.provides[id],stamp,activationId})
    }
  }
}
export const hasServiceContract=name=>!!services.get(name)

export function serviceContract(service,operation){
  const rules=services.get(service)?.operations
  const policy=rules&&Object.hasOwn(rules,operation)?rules[operation]:undefined
  return {write:policy?.write===true,timeout:policy?.timeout}
}

export function canSubscribe(service,version,grants=[],expectedProvider,expectedActivation){
  const provider=services.get(service)
  if(!provider||provider.version!==version)return false
  if(expectedProvider!==undefined&&provider.stamp!==expectedProvider)return false
  if(expectedActivation!==undefined&&provider.activationId!==expectedActivation)return false
  return !provider.requires||provider.requires.every(scope=>grants.includes(scope))
}
