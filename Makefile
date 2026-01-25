.PHONY: clean clean-linux reset reset-linux

clean:
	rm -f ~/Library/Application\ Support/app.fadogen.app/data/fadogen.db
	rm -f ~/Library/Application\ Support/app.fadogen.app/data/fadogen.db-shm
	rm -f ~/Library/Application\ Support/app.fadogen.app/data/fadogen.db-wal
	rm -rf ~/Library/Application\ Support/app.fadogen.app/cache/blobs/
	@echo "Database and blobs deleted"

clean-linux:
	rm -f ~/.local/share/app.fadogen.app/data/fadogen.db
	rm -f ~/.local/share/app.fadogen.app/data/fadogen.db-shm
	rm -f ~/.local/share/app.fadogen.app/data/fadogen.db-wal
	rm -rf ~/.local/share/app.fadogen.app/cache/blobs/
	@echo "Database and blobs deleted"

reset:
	rm -rf ~/Library/Application\ Support/app.fadogen.app/
	@echo "Application data deleted"

reset-linux:
	rm -rf ~/.local/share/app.fadogen.app/
	@echo "Application data deleted"
