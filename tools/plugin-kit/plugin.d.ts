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
    requiresServices?: Services
    uses?: Services
    layout?: boolean
    workspace?: {title:string, order?:number, theme?:string, setup?:string}
  }
  runtimeService?: {api:1, provides:Services, script?:string, executable?:string, contract?:object}
  contributes?: {tools: {
    name:string, title?:string, description?:string
    inputSchema:{type:'object', [key:string]:unknown}
    annotations?:{readOnlyHint?:boolean, destructiveHint?:boolean, openWorldHint?:boolean}
  }[]}
  views?: Record<string,{target:string, title:string, blocks:object[]}>
  toolMetadata?: {'local.rmt.actions.v1'?:Record<string,{macro:boolean, category?:string}>}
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
    h(tag:'button'): {textContent:string, onclick?:(event:unknown)=>void}
    mount(slot:string, node:unknown): void
  }
  tasks: {subscribe(handler:(snapshot:{active:readonly unknown[]})=>void):()=>void}
  services: {get(name:'tasks.navigation',version:1):{open():void}|undefined}
  storage: {get(key:string):unknown, set(key:string,value:unknown):Promise<void>}
}
export type Activate = (ctx:Context)=>void|Promise<void>
