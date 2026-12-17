local dependency = { class = true, protocol = true, actor = true }

local function kind_of(file, annotation)
  if annotation:find("^%(?%s*any%s") or annotation:find("^%(?%s*some%s") then
    return "protocol"
  end
  return file:type_kind(annotation)
end

regula.norm {
  id = "no-dependency-default",
  description = "Take a dependency whose type is a class, an actor or a protocol as a required argument instead of giving it a default value",
  check = function(file)
    for _, decl in ipairs(file.decls) do
      if decl.kind == "init" then
        for _, param in ipairs(decl.params) do
          if param.default_start and param.type_annotation then
            local kind = kind_of(file, param.type_annotation)
            if dependency[kind] then
              file:report {
                start = param.default_start,
                finish = param.default_finish,
                message = ("Take `%s` without a default; its type is a %s, so a test passes its own."):format(param.name, kind),
              }
            end
          end
        end
      end
    end
  end,
  examples = {
    valid = {
      "protocol Loading {}\nstruct Model {\n  init(loader: Loading) {}\n}",
      "struct Options {}\nstruct Model {\n  init(options: Options = Options(), count: Int = 0) {}\n}",
      "struct Model {\n  init(loader: Unknown = Unknown()) {}\n}",
      "protocol Loading {}\nstruct Model {\n  init(loader: any Loading) {}\n}",
    },
    invalid = {
      "protocol Loading {}\nstruct Loader: Loading {}\nstruct Model {\n  init(loader: Loading = Loader()) {}\n}",
      "final class Store {}\nstruct Model {\n  init(store: Store? = Store()) {}\n}",
      "protocol Loading {}\nstruct Loader: Loading {}\nstruct Model {\n  init(loader: any Loading = Loader()) {}\n}",
      "struct Model {\n  init(loader: (any Loading)? = nil) {}\n}",
      "#if DEBUG\nstruct Model {\n  init(loader: any /* why */ Loading = Loader()) {}\n}\n#endif",
    },
  },
}
