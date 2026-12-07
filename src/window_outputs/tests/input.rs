//! Inject normalized positions through the compositor's actual input event handler.
use smithay::backend::{input::*, winit::WinitVirtualDevice};

pub(super) struct Backend;
impl InputBackend for Backend {
    type Device = WinitVirtualDevice;
    type PointerMotionAbsoluteEvent = Position;
    type TouchDownEvent = Position;
    type TouchMotionEvent = Position;
    type TouchUpEvent = Position;
    type KeyboardKeyEvent = UnusedEvent;
    type PointerMotionEvent = UnusedEvent;
    type PointerAxisEvent = UnusedEvent;
    type PointerButtonEvent = UnusedEvent;
    type GestureSwipeBeginEvent = UnusedEvent;
    type GestureSwipeUpdateEvent = UnusedEvent;
    type GestureSwipeEndEvent = UnusedEvent;
    type GesturePinchBeginEvent = UnusedEvent;
    type GesturePinchUpdateEvent = UnusedEvent;
    type GesturePinchEndEvent = UnusedEvent;
    type GestureHoldBeginEvent = UnusedEvent;
    type GestureHoldEndEvent = UnusedEvent;
    type TouchCancelEvent = UnusedEvent;
    type TouchFrameEvent = UnusedEvent;
    type TabletToolAxisEvent = UnusedEvent;
    type TabletToolProximityEvent = UnusedEvent;
    type TabletToolTipEvent = UnusedEvent;
    type TabletToolButtonEvent = UnusedEvent;
    type SwitchToggleEvent = UnusedEvent;
    type SpecialEvent = UnusedEvent;
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Position(pub f64, pub f64);
impl Event<Backend> for Position {
    fn time(&self) -> InputTime {
        InputTime::from_millis(10)
    }
    fn device(&self) -> WinitVirtualDevice {
        WinitVirtualDevice
    }
}
impl AbsolutePositionEvent<Backend> for Position {
    fn x(&self) -> f64 {
        self.0
    }
    fn y(&self) -> f64 {
        self.1
    }
    fn x_transformed(&self, width: i32) -> f64 {
        self.0 * f64::from(width)
    }
    fn y_transformed(&self, height: i32) -> f64 {
        self.1 * f64::from(height)
    }
}
impl PointerMotionAbsoluteEvent<Backend> for Position {}
impl TouchEvent<Backend> for Position {
    fn slot(&self) -> TouchSlot {
        Some(0).into()
    }
}
impl TouchDownEvent<Backend> for Position {}
impl TouchMotionEvent<Backend> for Position {}
impl TouchUpEvent<Backend> for Position {}
