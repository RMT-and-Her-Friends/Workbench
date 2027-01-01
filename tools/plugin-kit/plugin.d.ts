/** 普通界面模板与清单贡献的静态类型。 */
export interface Plugin {
  $schema: 'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json'
  name: string
  displayName: string
  version: string
  description?: string
  extensions: {'local.rmt.workbench': Workbench}
}
type Services = Record<string, number>
export interface ServiceReference {publisher:string, contractId:string}
export interface ServiceHandle {
  readonly version:number
  readonly publisher?:string
  readonly contractId?:string
  readonly registration:string
  readonly providerName:string
  readonly provider:string
  readonly operations:readonly string[]
  supports(method:string):boolean
  call(method:string, params:object):Promise<unknown>
}
export interface ServiceContext {
  register(method:string, handler:(params:object, request:{signal:AbortSignal})=>unknown):void
}
export interface Workbench {
  requires?: {host?: string, capabilities?: string[], runtime?: Record<string,string>}
  frontend?: {
    api: 1
    permissions: string[]
    views?: string[]
    modules?: string[]
    commands?: {id:string}[]
    menus?: string[]
    provides?: Services
    serviceContracts?: Record<string,ServiceReference>
    servicePermissions?: Record<string,string[]>
    requiredOperations?: Record<string,string[]>
    requiresServices?: Services
    uses?: Services
    layout?: boolean
    workspace?: {title:string, order?:number, theme?:string, setup?:string}
  }
  runtimeService?: {api:1, provides:Services, script?:string, executable?:string, contract?:object}
  contributes?: {tools: {
    name:string, title?:string, description?:string
    inputSchema:{type:'object', [key:string]:unknown}
    outputSchema?:{type:'object', [key:string]:unknown}
    annotations?:{readOnlyHint?:boolean, destructiveHint?:boolean, openWorldHint?:boolean}
  }[]}
  views?: Record<string,{target:string, title:string, blocks:object[]}>
  toolAudiences?: Record<string,('interactive'|'automation'|'recording'|'monitor'|'view')[]>
  toolMetadata?: {'local.rmt.actions.v1'?:Record<string,{
    macro:boolean, category?:string, fieldOrder?:string[], editors?:Record<string,string>
    actionContract?:{publisher:string,id:string,major:number}
  }>}
}
// Node tool entry points receive this context, not a frontend context.
export interface ToolContext {
  readonly id: string
  readonly signal: AbortSignal
  onDispose(cleanup:()=>void|Promise<void>): void
  tools: {
    register<Args extends object>(id:string, handler:(args:Args, request:{signal:AbortSignal})=>
      ToolResult|Promise<ToolResult>): void
  }
}
export type ToolResult = string | {
  content: {type:string, [key:string]:unknown}[]
  isError?: boolean
  structuredContent?: Record<string,unknown>
}

export interface Context {
  id: string
  readonly signal: AbortSignal
  notify(message:string): void
  onDispose(cleanup:()=>void): void
  views: {
    h(tag:'button', className?:string, text?:string): Pick<HTMLButtonElement,'textContent'|'onclick'|'title'|'dataset'|'disabled'>
    mount(slot:string, node:unknown): void
  }
  tasks: {subscribe(handler:(snapshot:{active:readonly unknown[]})=>void):()=>void}
  services: {
    get(name:'tasks.navigation',version:1):{open():void}|undefined
    discover(id:string,version:number):Promise<ServiceHandle|undefined>
  }
  storage: {get(key:string):unknown, set(key:string,value:unknown):Promise<void>}
}
export type Activate = (ctx:Context)=>void|Promise<void>
