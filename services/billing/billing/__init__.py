"""Billing service: rupiah and crypto top-ups that credit gateway accounts exactly once.

Standard library only. It runs on a stock python:3.12-alpine image with this directory
mounted read-only at /app; see README.md for the contract and the environment.
"""

__version__ = "1.0.0"
