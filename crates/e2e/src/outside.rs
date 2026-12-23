use blance_testkit::{
    MockBreachList, MockDuitku, MockModel, MockOxapay, MockSmtp, MockTelegram, MockTripay, MockTurnstile,
};

/// Everything the service talks to, as stand-ins on this machine.
pub struct Outside {
    pub model: MockModel,
    pub tripay: MockTripay,
    pub duitku: MockDuitku,
    pub oxapay: MockOxapay,
    pub mail: MockSmtp,
    pub telegram: MockTelegram,
    pub turnstile: MockTurnstile,
    pub breach_list: MockBreachList,
}

impl Outside {
    pub(crate) async fn start() -> Self {
        Self {
            model: MockModel::start().await,
            tripay: MockTripay::start().await,
            duitku: MockDuitku::start().await,
            oxapay: MockOxapay::start().await,
            mail: MockSmtp::start().await,
            telegram: MockTelegram::start().await,
            turnstile: MockTurnstile::start().await,
            breach_list: MockBreachList::start().await,
        }
    }
}
