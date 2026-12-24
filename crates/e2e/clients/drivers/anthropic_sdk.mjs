import Anthropic from "@anthropic-ai/sdk";
import { serve } from "./loop.mjs";

const client = (ask) =>
  new Anthropic({
    baseURL: ask.base ?? process.env.CLIENT_BASE,
    apiKey: ask.key ?? process.env.CLIENT_KEY,
    defaultHeaders: ask.headers,
    maxRetries: ask.client?.max_retries ?? 2,
    timeout: ask.client?.timeout ? ask.client.timeout * 1000 : undefined,
  });

const text = (message) =>
  message.content
    .filter((block) => block.type === "text")
    .map((block) => block.text)
    .join("");

const tasks = {
  async create(ask) {
    const { data, response } = await client(ask).messages.create(ask.params).withResponse();
    return { message: data, headers: Object.fromEntries(response.headers) };
  },
  async stream(ask) {
    let events = 0;
    let said = "";
    const stream = client(ask).messages.stream(ask.params);
    stream.on("streamEvent", () => (events += 1));
    stream.on("text", (part) => (said += part));
    return { message: await stream.finalMessage(), events, text: said };
  },
  async raw_stream(ask) {
    const events = [];
    for await (const event of await client(ask).messages.create({ ...ask.params, stream: true })) events.push(event.type);
    return { events };
  },
  async leave(ask) {
    for await (const event of await client(ask).messages.create({ ...ask.params, stream: true })) {
      if (event.type === "content_block_delta") break;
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
      const message = await own.messages.stream({ ...params, messages }).finalMessage();
      stops.push(message.stop_reason);
      messages.push({ role: "assistant", content: message.content });
      const calls = message.content.filter((block) => block.type === "tool_use");
      if (calls.length > 0) {
        const results = calls.map((call) => ({ type: "tool_result", tool_use_id: call.id, content: ask.result }));
        messages.push({ role: "user", content: results });
      } else if (more.length > 0) {
        messages.push({ role: "user", content: more.shift() });
      } else {
        return { stops, text: text(message) };
      }
    }
  },
  async count(ask) {
    return { tokens: (await client(ask).messages.countTokens(ask.params)).input_tokens };
  },
  async models(ask) {
    const ids = [];
    for await (const model of client(ask).models.list()) ids.push(model.id);
    return { ids };
  },
  model: async (ask) => ({ model: await client(ask).models.retrieve(ask.id) }),
  get: async (ask) => ({ answer: await client(ask).get(ask.path) }),
};

await serve(tasks, (error) => error.errorCode);
