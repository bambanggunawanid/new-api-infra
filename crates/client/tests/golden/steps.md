# VS Code

- Run the command "Chat: Manage Language Models".
- Select "Add Models", then "Custom Endpoint".
- Enter a group name, a display name and the key. As the API type, choose "messages".
- VS Code opens chatLanguageModels.json. Add the model below to the entry it made, then save.
    {
      "vendor": "customendpoint",
      "apiType": "messages",
      "models": [
        {
          "id": "claude-opus-5-6",
          "name": "Model claude-opus-5-6",
          "url": "https://api.example.com/v1/messages",
          "toolCalling": true,
          "vision": true,
          "maxInputTokens": 200000,
          "maxOutputTokens": 32000
        }
      ]
    }

# Cline

- Open Cline's settings.
- API Provider: OpenAI Compatible
- Base URL: https://api.example.com/v1
- API Key: the key
- Model: claude-opus-5-6

# Aider

- Aider sends a temperature, and most models of today take none. Add this line to the file .aider.model.settings.yml in your home folder: - {"name":"openai/claude-opus-5-6","use_temperature":false}
- Set these variables, then start Aider with this model.
    export OPENAI_API_BASE="https://api.example.com/v1"
    export OPENAI_API_KEY="YOUR_API_KEY"
    aider --model openai/claude-opus-5-6

# llm

- Store the key under the name blance. Then add the endpoint with a model.
    llm keys set blance
    llm openai endpoint add https://api.example.com/v1 -m claude-opus-5-6 --key blance

# OpenAI SDK

- Set these variables. The base URL ends with /v1.
    export OPENAI_BASE_URL="https://api.example.com/v1"
    export OPENAI_API_KEY="YOUR_API_KEY"

# Anthropic SDK

- Set these variables. The base URL has no /v1.
    export ANTHROPIC_BASE_URL="https://api.example.com"
    export ANTHROPIC_API_KEY="YOUR_API_KEY"

