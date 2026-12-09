// Copyright 2023 The AccessKit Authors. All rights reserved.
// Licensed under the Apache License, Version 2.0 (found in
// the LICENSE-APACHE file) or the MIT license (found in
// the LICENSE-MIT file), at your option.

use accesskit::{ActionHandler, ActionRequest, Point};
use accesskit_consumer::{FullNodeId, Tree};
use hashbrown::{HashMap, HashSet};
use std::fmt::{Debug, Formatter};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, atomic::AtomicBool};
use windows::{Win32::UI::WindowsAndMessaging::IsWindowVisible, core::ComObject};

use crate::{node::PlatformNode, util::*, window_handle::WindowHandle};
// dpro: a table's rows realized on request (PATCHES.md, 6).
use crate::realize::{Realize, Realized};

pub(crate) trait ActionHandlerNoMut {
    fn do_action(&self, request: ActionRequest);

    // dpro: the app's realizer, if it gave one (PATCHES.md, 6). Called with no lock held.
    fn realize(&self, _request: &Realize) -> Realized {
        Realized::Unavailable
    }
}

pub(crate) struct ActionHandlerWrapper<H: ActionHandler + Send>(Mutex<H>);

impl<H: 'static + ActionHandler + Send> ActionHandlerWrapper<H> {
    pub(crate) fn new(inner: H) -> Self {
        Self(Mutex::new(inner))
    }
}

impl<H: ActionHandler + Send> ActionHandlerNoMut for ActionHandlerWrapper<H> {
    fn do_action(&self, request: ActionRequest) {
        self.0.lock().unwrap().do_action(request)
    }
}

pub(crate) struct Context {
    pub(crate) hwnd: WindowHandle,
    pub(crate) tree: RwLock<Tree>,
    pub(crate) action_handler: Arc<dyn ActionHandlerNoMut + Send + Sync>,
    pub(crate) is_placeholder: AtomicBool,
    platform_nodes: Mutex<HashMap<FullNodeId, ComObject<PlatformNode>>>,
    // dpro: the menus and tooltips whose opened event was raised and whose closed event wasn't
    // yet (PATCHES.md, 12 and 13).
    open: Mutex<HashSet<FullNodeId>>,
}

impl Debug for Context {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("hwnd", &self.hwnd)
            .field("tree", &self.tree)
            .field("action_handler", &"ActionHandler")
            .field("is_placeholder", &self.is_placeholder)
            .finish()
    }
}

impl Context {
    pub(crate) fn new(
        hwnd: WindowHandle,
        tree: Tree,
        action_handler: Arc<dyn ActionHandlerNoMut + Send + Sync>,
        is_placeholder: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            hwnd,
            tree: RwLock::new(tree),
            action_handler,
            is_placeholder: AtomicBool::new(is_placeholder),
            platform_nodes: Mutex::new(HashMap::new()),
            open: Mutex::new(HashSet::new()),
        })
    }

    // dpro: one opened event per menu or tooltip until it closes, and none while the window is
    // hidden (PATCHES.md, 12 and 13). Spike runs 45518426068 and 48353534289 heard MenuOpened and
    // ToolTipOpened once at a popup window's first open, which this adapter doesn't raise (its
    // tree is the answer to UI Automation's first ask), and twice at every reopen: UI Automation
    // raises it itself as the window shows.
    /// Whether `id`'s opened event is due here: its window is visible (a hidden window's is
    /// raised by UI Automation as the window shows), and it isn't open yet, and now is.
    pub(crate) fn opens(&self, id: FullNodeId) -> bool {
        // SAFETY: reads the window's style only; a destroyed window's handle answers false.
        let visible = unsafe { IsWindowVisible(self.hwnd.0) }.as_bool();
        visible && self.open.lock().unwrap().insert(id)
    }

    /// `id` closed (its closed event is raised either way: a menu a client read before the
    /// adapter was active was never opened here, and still closes).
    pub(crate) fn closes(&self, id: FullNodeId) {
        self.open.lock().unwrap().remove(&id);
    }

    pub(crate) fn read_tree(&self) -> RwLockReadGuard<'_, Tree> {
        self.tree.read().unwrap()
    }

    pub(crate) fn client_top_left(&self) -> Point {
        client_top_left(self.hwnd)
    }

    pub(crate) fn do_action(&self, request: ActionRequest) {
        self.action_handler.do_action(request);
    }

    // dpro: asks the app to build a row (PATCHES.md, 6). The caller holds no lock of the tree's.
    pub(crate) fn realize(&self, request: &Realize) -> Realized {
        self.action_handler.realize(request)
    }

    pub(crate) fn get_or_create_platform_node(
        self: &Arc<Self>,
        id: FullNodeId,
    ) -> ComObject<PlatformNode> {
        let mut platform_nodes = self.platform_nodes.lock().unwrap();
        if let Some(result) = platform_nodes.get(&id) {
            return result.clone();
        }

        let result = PlatformNode::new(self, id);
        platform_nodes.insert(id, result.clone());
        result
    }

    pub(crate) fn remove_platform_node(&self, id: FullNodeId) {
        let mut platform_nodes = self.platform_nodes.lock().unwrap();
        platform_nodes.remove(&id);
    }
}
