import { capabilityFilterTools, capabilityGroups } from "./logic";

/**
 * The pure decisions behind the Tools catalogue: grouping, filtering and the schema
 * summariser. No React, no fetch; the component tests exercise the states and this module is where
 * the rules are provable.
 */

/** The operator's order for the built-in groups; anything unnamed follows alphabetically. */
const BUILTIN_ORDER = ["terminal", "files", "screen", "browser", "runs", "host", "plugins"];

/**
 * What grouping and filtering read from one catalogue entry. The page's `CatalogueTool` is the
 * production shape; the wider `source` keeps the plugin-source grouping tests (the wasm's own
 * vocabulary) expressible.
 */
export type CapabilityTool = {
  name: string;
  description?: string;
  source: string;
  capability: string;
  destructive: boolean | null;
};

export type CapabilityGroup<T extends CapabilityTool = CapabilityTool> = {
  name: string;
  source: string;
  plugin: string | null;
  description: string;
  tools: T[];
  destructive: number;
};

export function groupByCapability<T extends CapabilityTool>(tools: T[]): CapabilityGroup<T>[] {
  // `localeCompare` is ICU collation, a platform service: the order is decided here, in JS, and
  // the wasm groups the list it is given (so "first member" means "first alphabetically").
  const sorted = [...tools].sort((left, right) => left.name.localeCompare(right.name));
  const groups = capabilityGroups(JSON.stringify(sorted)) as CapabilityGroup<T>[];

  const rank = (name: string) => {
    const at = BUILTIN_ORDER.indexOf(name);
    return at >= 0 ? at : BUILTIN_ORDER.length;
  };
  // An empty plugin name is falsy in JS: it is a built-in group, as it always was.
  const built = groups
    .filter((group) => !group.plugin)
    .sort((left, right) => rank(left.name) - rank(right.name) || left.name.localeCompare(right.name));
  const plugins = groups
    .filter((group) => group.plugin)
    .sort((left, right) => left.name.localeCompare(right.name));
  return [...built, ...plugins];
}

/** Filter on name, description or capability. The capability name is what the group line shows. */
export function filterTools<T extends CapabilityTool>(tools: T[], query: string): T[] {
  // A blank query is the catalogue ITSELF, not an equal copy of it: callers compare the array.
  // The wasm applies the same rule to the matching (trim + lowercase); the identity is a JS
  // contract it cannot express, so it is kept here.
  if (query.trim() === "") return tools;
  return capabilityFilterTools(JSON.stringify(tools), query) as T[];
}

export type FieldType = "string" | "number" | "integer" | "boolean" | "enum" | "array" | "object" | "unknown";

export type SchemaField = {
  name: string;
  type: FieldType;
  required: boolean;
  description: string;
};

export type SchemaSummary = {
  fields: SchemaField[];
};

type SchemaObject = {
  type?: unknown;
  properties?: unknown;
  required?: unknown;
  enum?: unknown;
  description?: unknown;
};

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function fieldType(property: SchemaObject): FieldType {
  if (Array.isArray(property.enum)) return "enum";
  const type = typeof property.type === "string" ? property.type : null;
  if (
    type === "string" ||
    type === "number" ||
    type === "integer" ||
    type === "boolean" ||
    type === "array" ||
    type === "object"
  ) {
    return type;
  }
  if (object(property.properties)) return "object";
  // A `oneOf`/`anyOf`/`$ref` or a schema with no type at all is not one control.
  return "unknown";
}

/** Summarise a tool's input schema as the fields the catalogue lists. */
export function summariseSchema(schema: unknown): SchemaSummary {
  const root = object(schema);
  const properties = object(root?.properties) ?? {};
  const required = Array.isArray(root?.required)
    ? root.required.filter((name): name is string => typeof name === "string")
    : [];

  const fields: SchemaField[] = Object.entries(properties).map(([name, value]) => {
    const property = object(value) ?? {};
    return {
      name,
      type: fieldType(property),
      required: required.includes(name),
      description: typeof property.description === "string" ? property.description : ""
    };
  });

  return { fields };
}
