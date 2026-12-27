use super::*;
use windows::ApplicationModel::Calls::{
    PhoneCallAudioDevice as Endpoint, TransportDeviceAudioRoutingStatus as Capability,
};

const ANSWER_WINDOW: Duration = Duration::from_secs(8);
const DIAL_WINDOW: Duration = Duration::from_secs(120);
const VERIFY_WINDOW: Duration = Duration::from_secs(4);

#[derive(Default)]
pub(super) struct Routing {
    // Never use a phone number or a contact name to associate a pending command.
    call_id: Option<HSTRING>,
    accepted_here: Option<Instant>,
    verifying: Option<(Endpoint, Instant)>,
    error: Option<&'static str>,
}

pub(super) struct AudioInfo {
    pub label: String,
    pub to_pc: bool,
    pub to_phone: bool,
}

#[derive(Clone, Copy)]
struct State {
    status: PhoneCallStatus,
    actual: Endpoint,
    capability: Capability,
}

impl State {
    fn read(transport: &PhoneLineTransportDevice, call: Option<&PhoneCall>) -> Self {
        Self {
            status: call
                .and_then(|c| c.Status().ok())
                .unwrap_or(PhoneCallStatus::Ended),
            actual: call
                .and_then(|c| c.AudioDevice().ok())
                .unwrap_or(Endpoint::Unknown),
            capability: transport
                .AudioRoutingStatus()
                .unwrap_or(Capability::Unknown),
        }
    }

    fn allowed(self, target: Endpoint) -> bool {
        self.status == PhoneCallStatus::Talking
            && self.actual != target
            && match target {
                Endpoint::LocalDevice => self.capability == Capability::CanRouteToLocalDevice,
                Endpoint::RemoteDevice => true,
                _ => false,
            }
    }
}

impl Routing {
    pub fn accepted(&mut self, call: &PhoneCall) {
        self.started_here(call, ANSWER_WINDOW);
    }

    pub fn dialed(&mut self, call: &PhoneCall) {
        self.started_here(call, DIAL_WINDOW);
    }

    fn started_here(&mut self, call: &PhoneCall, window: Duration) {
        *self = Self::default();
        if let Ok(id) = call.CallId() {
            if !id.is_empty() {
                self.call_id = Some(id);
                self.accepted_here = Some(Instant::now() + window);
            }
        }
    }

    // An answer in Phone Link, on the iPhone, or on another call must never
    // cause audio to move. A late capability change must not steal it either.
    fn auto_route(&mut self, id: Option<HSTRING>, state: State, now: Instant) -> bool {
        if self.call_id != id || state.status == PhoneCallStatus::Ended {
            *self = Self {
                call_id: id,
                ..Default::default()
            };
        }
        let Some(deadline) = self.accepted_here else {
            return false;
        };
        if now >= deadline || state.status == PhoneCallStatus::Held {
            self.accepted_here = None;
            return false;
        }
        if state.status != PhoneCallStatus::Talking {
            return false;
        }
        // Even after a long ring, only allow a short transition on pickup.
        self.accepted_here = Some(deadline.min(now + ANSWER_WINDOW));
        if state.actual == Endpoint::LocalDevice {
            self.accepted_here = None;
            return false;
        }
        if state.allowed(Endpoint::LocalDevice) {
            self.accepted_here = None;
            return true;
        }
        false
    }

    pub fn request(
        &mut self,
        transport: &PhoneLineTransportDevice,
        call: &PhoneCall,
        target: Endpoint,
    ) {
        self.accepted_here = None;
        let state = State::read(transport, Some(call));
        if !state.allowed(target) || self.verifying.is_some() {
            return;
        }
        self.error = None;
        let result = call.ChangeAudioDeviceAsync(target).and_then(|op| op.join());
        trace(format_args!(
            "audio target={} result={:?}",
            target.0,
            result.as_ref().map(|s| s.0).map_err(|e| e.code().0)
        ));
        match result {
            Ok(PhoneCallOperationStatus::Succeeded) => {
                self.verifying = Some((target, Instant::now() + VERIFY_WINDOW));
            }
            Ok(PhoneCallOperationStatus::TimedOut) => {
                self.error = Some("Истекло время переключения")
            }
            Ok(PhoneCallOperationStatus::ConnectionLost) => self.error = Some("Связь потеряна"),
            Ok(PhoneCallOperationStatus::InvalidCallState) => self.error = Some("Статус изменился"),
            _ => self.error = Some("Не удалось переключить"),
        }
    }

    pub fn refresh(
        &mut self,
        transport: &PhoneLineTransportDevice,
        call: Option<&PhoneCall>,
    ) -> AudioInfo {
        let id = call.and_then(|c| c.CallId().ok());
        let mut state = State::read(transport, call);
        if self.auto_route(id, state, Instant::now()) {
            if let Some(call) = call {
                self.request(transport, call, Endpoint::LocalDevice);
                state = State::read(transport, Some(call));
            }
        }
        self.info(state, Instant::now())
    }

    fn info(&mut self, state: State, now: Instant) -> AudioInfo {
        if let Some((target, deadline)) = self.verifying {
            if state.actual == target {
                self.verifying = None;
            } else if now >= deadline {
                self.verifying = None;
                self.error = Some("Маршрут не подтверждён");
            }
        }
        let capability = match state.capability {
            Capability::CanRouteToLocalDevice => "Звук на ПК доступен",
            Capability::CannotRouteToLocalDevice => "Звук на ПК недоступен",
            _ => "Доступность звука на ПК неизвестна",
        };
        let mut label = if state.status == PhoneCallStatus::Talking {
            let actual = match state.actual {
                Endpoint::LocalDevice => "Звук на ПК",
                Endpoint::RemoteDevice => "Звук на iPhone",
                _ => "Маршрут неизвестен",
            };
            if state.capability != Capability::CanRouteToLocalDevice
                && state.actual != Endpoint::LocalDevice
            {
                format!("{actual} · {capability}")
            } else {
                actual.to_owned()
            }
        } else {
            capability.to_owned()
        };
        if self.verifying.is_some() {
            label.push_str(" · Переключение…");
        } else if let Some(error) = self.error {
            label.push_str(" · ");
            label.push_str(error);
        }
        AudioInfo {
            label,
            to_pc: self.verifying.is_none() && state.allowed(Endpoint::LocalDevice),
            to_phone: self.verifying.is_none() && state.allowed(Endpoint::RemoteDevice),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talking() -> State {
        State {
            status: PhoneCallStatus::Talking,
            actual: Endpoint::RemoteDevice,
            capability: Capability::CanRouteToLocalDevice,
        }
    }
    fn answered(now: Instant) -> Routing {
        Routing {
            call_id: Some("a".into()),
            accepted_here: Some(now + ANSWER_WINDOW),
            ..Default::default()
        }
    }

    #[test]
    fn only_same_call_answered_here_can_switch_once() {
        let now = Instant::now();
        let id = Some(HSTRING::from("a"));
        let mut route = Routing::default();
        assert!(!route.auto_route(id.clone(), talking(), now));
        let mut route = answered(now);
        assert!(!route.auto_route(
            id.clone(),
            State {
                status: PhoneCallStatus::Incoming,
                ..talking()
            },
            now
        ));
        assert!(route.auto_route(id.clone(), talking(), now));
        assert!(!route.auto_route(id.clone(), talking(), now));
        assert!(!answered(now).auto_route(Some("b".into()), talking(), now));
        assert!(!answered(now).auto_route(None, talking(), now));
        assert!(!answered(now).auto_route(id, talking(), now + ANSWER_WINDOW));
    }

    #[test]
    fn outbound_ringing_waits_for_matching_pickup_then_expires() {
        let now = Instant::now();
        let mut route = Routing {
            call_id: Some("outbound".into()),
            accepted_here: Some(now + DIAL_WINDOW),
            ..Default::default()
        };
        let id = route.call_id.clone();
        let pickup = now + Duration::from_secs(30);
        assert!(!route.auto_route(
            id.clone(),
            State {
                status: PhoneCallStatus::Dialing,
                ..talking()
            },
            now
        ));
        assert!(!route.auto_route(
            id.clone(),
            State {
                capability: Capability::Unknown,
                ..talking()
            },
            pickup
        ));
        assert_eq!(route.accepted_here, Some(pickup + ANSWER_WINDOW));
        assert!(route.auto_route(id.clone(), talking(), pickup));
        assert!(!route.auto_route(id, talking(), pickup));
    }

    #[test]
    fn disabled_routes_never_offer_pc() {
        let now = Instant::now();
        for capability in [Capability::Unknown, Capability::CannotRouteToLocalDevice] {
            let state = State {
                capability,
                ..talking()
            };
            let mut route = answered(now);
            assert!(!route.auto_route(Some("a".into()), state, now));
            let view = route.info(state, now);
            assert!(!view.to_pc && !view.to_phone);
        }
        for status in [
            PhoneCallStatus::Held,
            PhoneCallStatus::Incoming,
            PhoneCallStatus::Ended,
        ] {
            let view = Routing::default().info(
                State {
                    status,
                    ..talking()
                },
                now,
            );
            assert!(!view.to_pc && !view.to_phone);
        }
    }

    #[test]
    fn requested_route_is_not_reported_until_windows_confirms_it() {
        let now = Instant::now();
        let mut route = Routing {
            verifying: Some((Endpoint::LocalDevice, now + VERIFY_WINDOW)),
            ..Default::default()
        };
        let view = route.info(talking(), now);
        assert!(view.label.starts_with("Звук на iPhone"));
        assert!(!view.to_pc && !view.to_phone);
        let view = route.info(
            State {
                actual: Endpoint::LocalDevice,
                ..talking()
            },
            now,
        );
        assert_eq!(view.label, "Звук на ПК");
        assert!(!view.to_pc && view.to_phone);
        route.verifying = Some((Endpoint::LocalDevice, now + VERIFY_WINDOW));
        let view = route.info(talking(), now + VERIFY_WINDOW);
        assert!(view.label.contains("не подтверждён"));
        assert!(view.to_pc && !view.to_phone);
    }
}
