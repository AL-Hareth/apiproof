# Finding routes

Where each framework defines its HTTP routes, and how it writes path parameters. Record every route with `apiproof inventory add`, using the line where the route is defined (the decorator, the `get(...)` call or the route entry). You can pass paths in the framework's own syntax; apiproof rewrites them as `{name}`.

General rules, for any framework:

- **Resolve the full path.** Join every prefix on the way down: mounted routers, route groups, controller prefixes, blueprints, API versions (`/api/v1`). The inventory path is what a client sends.
- **One entry per method.** A route that accepts `GET` and `POST` is two endpoints. Expand "all methods" or resource shortcuts into the methods they really register.
- **Skip what isn't the app's API**: static files, health checks the user doesn't care about, framework admin pages, docs UIs. When unsure, include it.
- **Prefer the framework's own route list** when you can run it (`rails routes`, `php artisan route:list`, `python manage.py show_urls`), then find each route's definition for `source`.
- `source.file` is relative to the project root (the directory that holds `.apiproof/`), with `/` separators.

| Framework | Where routes live | Parameters | Route list |
| --- | --- | --- | --- |
| Express | `app.get(...)`, `router.post(...)`; prefixes from `app.use('/api', router)` | `:id`, `:id?` | none built in |
| Fastify | `fastify.get(...)`, `fastify.route({ method, url })`; prefixes from `register(plugin, { prefix })` | `:id` | `fastify.printRoutes()` |
| NestJS | `@Controller('users')` plus `@Get(':id')`, `@Post()` on methods; global prefix from `app.setGlobalPrefix` | `:id` | none built in |
| FastAPI | `@app.get("/users/{id}")`, `@router.post(...)`; prefixes from `APIRouter(prefix=...)` and `include_router(..., prefix=...)` | `{id}`, `{path:path}` | `app.routes` |
| Flask | `@app.route("/users/<int:id>", methods=[...])`, `@bp.get(...)`; prefixes from `register_blueprint(bp, url_prefix=...)` | `<id>`, `<int:id>` | `flask routes` |
| Django / DRF | `urls.py`: `path("users/<int:id>/", view)`, `include(...)` prefixes; DRF `router.register("users", ViewSet)` expands to list/detail routes | `<int:id>`, regex groups in `re_path` | `python manage.py show_urls` (django-extensions) |
| Rails | `config/routes.rb`: `get "/users/:id"`, `resources :users` (expands to index, show, create, update, destroy), `namespace`/`scope` prefixes | `:id` | `bin/rails routes` |
| Laravel | `routes/api.php` (prefixed `/api`), `routes/web.php`: `Route::get('/users/{id}', ...)`, `Route::apiResource(...)`, `Route::prefix(...)->group(...)` | `{id}`, `{id?}` | `php artisan route:list` |
| Spring | `@RestController` with `@RequestMapping("/users")` on the class, `@GetMapping("/{id}")`, `@PostMapping` on methods | `{id}`, `{id:\d+}` | Actuator `/actuator/mappings` |
| ASP.NET Core | Controllers: `[Route("api/[controller]")]` plus `[HttpGet("{id}")]`; minimal APIs: `app.MapGet("/users/{id}", ...)`, `MapGroup` prefixes | `{id}`, `{id:int}`, `{id?}` | none built in |
| Gin / Echo (Go) | `r.GET("/users/:id", h)`, `e.POST(...)`; prefixes from `r.Group("/api")` | `:id`, `*path` | Gin prints routes in debug mode; `e.Routes()` |
| Axum / Actix (Rust) | Axum: `Router::new().route("/users/{id}", get(h).post(h2))`, `nest("/api", ...)`; Actix: `#[get("/users/{id}")]`, `web::scope("/api")` | Axum `{id}` (0.8+) or `:id` (older), `{*rest}`; Actix `{id}` | none built in |
| Phoenix | `lib/*_web/router.ex`: `get "/users/:id"`, `resources "/users"`, `scope "/api"` | `:id` | `mix phx.routes` |

## Recording them

Collect the endpoints into a JSON array and add them in one call:

```json
[
  { "method": "GET", "path": "/api/users", "source": { "file": "src/routes/users.ts", "line": 12 }, "framework": "express" },
  { "method": "GET", "path": "/api/users/:id", "source": { "file": "src/routes/users.ts", "line": 20 }, "framework": "express" },
  { "method": "POST", "path": "/api/users", "source": { "file": "src/routes/users.ts", "line": 31 }, "framework": "express" }
]
```

Pipe it to `apiproof inventory add --json -`. Nothing is written if any entry is invalid; every problem is reported at once with its position in your input. Then run `apiproof coverage` to see what needs tests.
