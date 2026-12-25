/** Public v2 data contract. No window DOM, native transport or shell registry is exposed. */
type Id = `${string}.${string}`
type Version = `${number}.${number}.${number}`
type Range = Version | `^${Version}`
type Permission = 'storage.private' | 'platform.info' | 'startup' | 'resident'
interface Titled {id: Id; titleKey: string}
interface Entry extends Titled {
  glyph?: string
  key?: string
  keyScope?: 'main' | 'aux' | 'bottom' | 'page'
  menu?: 'workbench' | 'view' | 'page'
  /** Command only: callable through the bridge and extension points, but omitted from the command palette and shortcut settings. It must not declare a shortcut key. */
  hidden?: boolean
}
type Control = {titleKey:string} & (
  {kind:'text'|'empty'} | {kind:'list';items:string[]} |
  {kind:'button';command:Id} | {kind:'field';setting:Id}
)
type Surface = Entry & {backend?: boolean} & (
  {ui:string;optional?:boolean;content?:never} | {content:Control[];ui?:never}
)
type Setting = Titled & (
  {kind:'boolean';default:boolean} |
  {kind:'integer';min:number;max:number;default:number} |
  {kind:'enum';values:string[];labelKeys:Record<string,string>;default:string}
)
type Dependency = {id:Id;range:Range}
type Contract = {id:Id;version:Version}
export interface PackageManifest extends Titled {
  protocol: 2
  snapshotVersion?: number
  version: Version
  hostApi: Range
  icon?: string
  runtime?: {entries:Record<string,string>}
  permissions?: Permission[]
  commands?: Entry[]
  views?: (Surface & {region?:'left'|'right'|'bottom';container?:Id;actions?:Id[]})[]
  pages?: Surface[]
  settings?: Setting[]
  provides?: Contract[]
  uses?: Dependency[]
  requires?: Dependency[]
  extensionPoints?: (Contract & {schema:string})[]
  contributes?: {
    point:Id
    range:Range
    items:({id:Id;titleKey?:string;command?:Id;order?:number}&Record<string,unknown>)[]
  }[]
}
export interface LocalPackage {
  manifest: PackageManifest
  /** Package-relative name to standard Base64. Excludes extension.json. */
  files: Record<string,string>
}
export interface Environment {
  lang:'zh-CN'|'en'
  texts:Record<string,string>
  theme:'light'|'dark'
  variables:Record<string,string>
  palette:string
  primary:string
  density:string
  visible:boolean
  width:number
  height:number
}
export interface SurfaceBridge {
  view:Id
  state:unknown
  dirty:boolean
  model:unknown
  environment:Environment
  events:EventTarget
  snapshot(data:unknown,dirty?:boolean):Promise<void>
  dispatch(data:unknown):Promise<unknown>
  command(id:Id,data?:unknown):Promise<unknown>
}
declare global {
  var workbench:Promise<Readonly<SurfaceBridge>>
}
