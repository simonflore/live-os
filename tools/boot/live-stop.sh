#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
# Runs on the MPC, as root. Stops the live system (superd forwards the stop to the engine) and
# starts the stock MPC app again. Safe to run when nothing is running.
systemctl stop mpc-live 2>/dev/null || true
systemctl stop mpc-live-net.timer 2>/dev/null || true
systemctl start acvs
systemctl is-active acvs
