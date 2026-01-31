.PHONY: clean clean-linux reset reset-linux

clean:
	rm -f ~/Library/Application\ Support/app.spin.app/data/spin.db
	rm -f ~/Library/Application\ Support/app.spin.app/data/spin.db-shm
	rm -f ~/Library/Application\ Support/app.spin.app/data/spin.db-wal
	rm -rf ~/Library/Application\ Support/app.spin.app/cache/blobs/
	@echo "Database and blobs deleted"

clean-linux:
	rm -f ~/.local/share/app.spin.app/data/spin.db
	rm -f ~/.local/share/app.spin.app/data/spin.db-shm
	rm -f ~/.local/share/app.spin.app/data/spin.db-wal
	rm -rf ~/.local/share/app.spin.app/cache/blobs/
	@echo "Database and blobs deleted"

reset:
	rm -rf ~/Library/Application\ Support/app.spin.app/
	@echo "Application data deleted"

reset-linux:
	rm -rf ~/.local/share/app.spin.app/
	@echo "Application data deleted"
