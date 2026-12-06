#!/bin/sh
set -eu
lighttracker check "$1"
lighttracker render "$1" --into "$2"
