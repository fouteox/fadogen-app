.PHONY: clean

clean:
	rm -f ~/Library/Application\ Support/app.fadogen.app/data/fadogen.db
	rm -rf ~/Library/Application\ Support/app.fadogen.app/cache/blobs/
	@echo "Database and blobs deleted"
