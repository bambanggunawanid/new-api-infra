import OpenAI from "openai";
import { serve } from "./loop.mjs";

const client = (ask) =>
  new OpenAI({
    baseURL: ask.base ?? `${process.env.CLIENT_BASE}/v1`,
    apiKey: ask.key ?? process.env.CLIENT_KEY,
    defaultHeaders: ask.headers,
    maxRetries: ask.client?.max_retries ?? 2,
    timeout: ask.client?.timeout ? ask.client.timeout * 1000 : undefined,
  });

const whole = async (promise) => {
  const { data, response } = await promise.withResponse();
  return { message: data, headers: Object.fromEntries(response.headers) };
};

const tasks = {
  chat: (ask) => whole(client(ask).chat.completions.create(ask.params)),
  async chat_stream(ask) {
    let [said, finish, usage, chunks] = ["", null, null, 0];
    for await (const chunk of await client(ask).chat.completions.create({ ...ask.params, stream: true })) {
      chunks += 1;
      for (const choice of chunk.choices) {
        said += choice.delta.content ?? "";
        finish = choice.finish_reason ?? finish;
      }
      usage = chunk.usage ?? usage;
    }
    return { text: said, finish, usage, chunks };
  },
  respond: (ask) => whole(client(ask).responses.create(ask.params)),
  async respond_stream(ask) {
    let [said, last] = ["", null];
    const events = [];
    for await (const event of await client(ask).responses.create({ ...ask.params, stream: true })) {
      events.push(event.type);
      if (event.type === "response.output_text.delta") said += event.delta;
      last = event.response ?? last;
    }
    return { text: said, message: last, events };
  },
  async leave(ask) {
    if (ask.params.messages) {
      for await (const chunk of await client(ask).chat.completions.create({ ...ask.params, stream: true })) {
        if (chunk.choices[0]?.delta.content) break;
      }
    } else {
      for await (const event of await client(ask).responses.create({ ...ask.params, stream: true })) {
        if (event.type === "response.output_text.delta") break;
      }
    }
    return {};
  },
  async tools(ask) {
    const own = client(ask);
    const { messages: first, ...params } = ask.params;
    const messages = [...first];
    const more = [...(ask.then ?? [])];
    const stops = [];
    while (true) {
      const { choices } = await own.chat.completions.create({ ...params, messages });
      const [{ message, finish_reason: stop }] = choices;
      stops.push(stop);
      messages.push(message);
      const calls = message.tool_calls ?? [];
      for (const call of calls) messages.push({ role: "tool", tool_call_id: call.id, content: ask.result });
      if (calls.length > 0) continue;
      if (more.length === 0) return { stops, text: message.content };
      messages.push({ role: "user", content: more.shift() });
    }
  },
  async respond_tools(ask) {
    const own = client(ask);
    const { input, ...params } = ask.params;
    const items = [...input];
    const more = [...(ask.then ?? [])];
    let turns = 0;
    while (true) {
      const response = await own.responses.create({ ...params, input: items });
      turns += 1;
      items.push(...response.output);
      const calls = response.output.filter((item) => item.type === "function_call");
      for (const call of calls) items.push({ type: "function_call_output", call_id: call.call_id, output: ask.result });
      if (calls.length > 0) continue;
      if (more.length === 0) return { turns, text: response.output_text };
      items.push({ role: "user", content: more.shift() });
    }
  },
  async embed(ask) {
    const result = await client(ask).embeddings.create(ask.params);
    return { vectors: result.data.map((item) => item.embedding), usage: result.usage };
  },
  async models(ask) {
    const ids = [];
    for await (const model of client(ask).models.list()) ids.push(model.id);
    return { ids };
  },
  model: async (ask) => ({ model: await client(ask).models.retrieve(ask.id) }),
  get: async (ask) => ({ answer: await client(ask).get(ask.path) }),
};

await serve(tasks, (error) => error.code);
