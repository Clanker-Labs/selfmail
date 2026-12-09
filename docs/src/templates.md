# Templates

A template is a subject, an HTML body and a text body stored on the server, with `{{ }}` tags for the parts that change. Your app sends the template's name and the values; the wording lives in selfmail, where you can edit it in the platform without a deploy.

The engine is under 100 lines in [`src/templates.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/templates.rs). The endpoints are in [`src/api/templates.rs`](https://github.com/Clanker-Labs/selfmail/blob/master/src/api/templates.rs).

## Syntax

| Tag | Output |
| --- | --- |
| `{{ name }}` | The value. In the HTML body it's escaped, so `<` becomes `&lt;` |
| `{{{ name }}}` | The value, not escaped. Only for markup you trust |
| `{{ name \| there }}` | The value, or `there` if it's missing or empty |
| `{{ user.city }}` | A value inside an object, by dotted path |

The rules are short on purpose:

- A missing variable renders as nothing. One contact without a first name shouldn't stop a broadcast to ten thousand others, so use a fallback where a blank would read badly.
- `null` and `""` count as missing, so they get the fallback too.
- Numbers and booleans print as you'd expect (`3`, `true`). Objects and arrays print as JSON.
- The subject and the text body are never escaped. Only `{{ }}` in the HTML body is.
- Spaces inside the braces are optional. `{{name}}` works.
- A `{{` without a closing `}}` is left as it is.
- There are no loops, conditions or includes. Build lists in your app and pass them with `{{{ }}}`, or keep the logic in your code and the wording in the template.

Escaping in practice:

```json
{"variables": {"name": "Ada <3"}}
```

| In the HTML body | Renders as |
| --- | --- |
| `Hi {{ name }}` | `Hi Ada &lt;3` (shows as *Hi Ada <3*) |
| `Hi {{{ name }}}` | `Hi Ada <3` (the `<3` is read as the start of a tag) |

## Create one

In the platform, **Templates → New template** gives you an editor with a live preview and the list of variables it uses. Or with the API:

```bash
curl -sS http://127.0.0.1:8110/v1/templates \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "name": "welcome",
    "subject": "Welcome to Acme, {{ first_name | there }}",
    "html": "<h1>Hi {{ first_name | there }}</h1><p>Your {{ plan }} plan is ready.</p>",
    "text": "Hi {{ first_name | there }},\n\nYour {{ plan }} plan is ready."
  }'
```

```json
{"id":3}
```

| Field | Required | Notes |
| --- | --- | --- |
| `name` | yes | Unique. A duplicate is a `409` |
| `subject` | no | Can be empty; then every send must pass a `subject` |
| `html`, `text` | one of them | With only `html`, a text part is generated when the email is sent |

## Send with it

Refer to it by name or by id:

```bash
curl -sS http://127.0.0.1:8110/v1/emails \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "to": "ada@example.org",
    "template": "welcome",
    "variables": {"first_name": "Ada", "plan": "Pro"}
  }'
```

- `"template": "welcome"` looks up by name, exactly as written. `"template": 3` or `"template_id": 3` looks up by id. Note that `"3"` in quotes is a name.
- An unknown template is a `400` and nothing is queued.
- `subject`, `html` or `text` in the request replace the template's. Use that to change the subject of one send.
- The email is rendered when it's queued. Editing or deleting the template afterwards doesn't change emails already on the queue, including scheduled ones.

## Variables without a stored template

Send `variables` with your own `subject`, `html` or `text` and they're filled in the same way, with no stored template:

```json
{
  "to": "ada@example.org",
  "subject": "Your order {{ order.id }} has shipped",
  "text": "Hi {{ name | there }}, it should arrive by {{ order.eta }}.",
  "variables": {"name": "Ada", "order": {"id": "1042", "eta": "Friday"}}
}
```

A send with no template and no `variables` goes out exactly as written, `{{` included. Once either is there, every `{{ }}` is read as a tag, so if your content also has one for another reason (a code sample in a newsletter, say), write it as HTML entities (`&#123;&#123;`) in the HTML body.

## Preview

`POST /v1/templates/render` runs the same engine without sending anything. The platform's live preview uses it.

```bash
curl -sS http://127.0.0.1:8110/v1/templates/render \
  -H "X-API-Key: $SELFMAIL_KEY" \
  -H "Content-Type: application/json" \
  -d '{"subject": "Hi {{ name | there }}", "html": "<p>{{ name }}</p>", "variables": {"name": "Ada <3"}}'
```

```json
{"html":"<p>Ada &lt;3</p>","subject":"Hi Ada <3","text":null}
```

It takes the template source, not a stored template's id: fetch the template first if you want to preview a stored one.

## Manage

| Call | Does |
| --- | --- |
| `GET /v1/templates` | All templates, sorted by name |
| `GET /v1/templates/:id` | One template |
| `PUT /v1/templates/:id` | Replace it. Send every field: a field left out becomes empty. Returns `{"id": 3}` |
| `DELETE /v1/templates/:id` | Delete it. `204` |

A template looks like this:

```json
{
  "created_at": "2026-12-09 10:02:11",
  "html": "<h1>Hi {{ first_name | there }}</h1><p>Your {{ plan }} plan is ready.</p>",
  "id": 3,
  "name": "welcome",
  "subject": "Welcome to Acme, {{ first_name | there }}",
  "text": "Hi {{ first_name | there }},\n\nYour {{ plan }} plan is ready.",
  "updated_at": "2026-12-09 10:02:11",
  "variables": ["first_name", "plan"]
}
```

`variables` lists the names the template uses, so whoever writes the send call knows what to pass.

## In broadcasts

[Broadcasts](broadcasts.md) use the same engine, filled in once per contact. The variables there are the contact's `email`, `first_name` and `last_name`, everything in the contact's `data`, and `unsubscribe_url`. Creating a broadcast with `template_id` copies that template's subject and bodies into it; later edits to the template don't change the broadcast.
